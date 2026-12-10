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
pub const HELPER_PATH: &str = "/home/stoat/.stoat-browser/js";
/// The kernel-enforced root for a document's JavaScript content process. It
/// is the helper's own directory, so the helper can read the driver below it
/// and nothing else: the profile, the user's home and the system tree are all
/// outside the root. The helper binary is verified before launch and is read
/// by the kernel as the executable image, not through the sandbox.
pub const CONTENT_ROOT: &str = "/home/stoat/.stoat-browser";
/// Temporary driver written for each document. It contains page source only,
/// never a cached result, and is overwritten before every launch.
pub const DRIVER_PATH: &str = "/home/stoat/.stoat-browser/run.js";
/// SHA-256 of the stripped static shell used for the integration pass. A
/// mismatch is refused rather than executing an unexpected binary.
pub const HELPER_SHA256: [u8; 32] = [
    0x28, 0x99, 0x9c, 0xf5, 0x69, 0x37, 0x31, 0x2d, 0x8d, 0x17, 0x5c, 0x4f, 0xd3, 0x27, 0xf2, 0x4f, 0xbe, 0xc3,
    0x74, 0xbb, 0xc9, 0x43, 0x00, 0x3e, 0x05, 0x10, 0x55, 0x35, 0x7d, 0xa9, 0x38, 0xf0,
];
pub const TIMEOUT_MS: u64 = 30_000;
const MAX_DRIVER_BYTES: usize = 1_500_000;
const MAX_NODES: usize = 4_000;
/// A single shell protocol line is bounded. The helper is untrusted code: a
/// compromised or buggy shell must not be able to make the browser allocate an
/// unbounded line or buffer while waiting for a newline.
pub const MAX_LINE_BYTES: usize = 512 * 1024;
/// Total unconsumed protocol text. Anything larger means the helper is not
/// speaking the line protocol (or is flooding it), so the browser kills it.
pub const MAX_BUFFER_BYTES: usize = 2 * 1024 * 1024;

/// One `<script>` in page order. `src` is set for an external script; `text`
/// stays `None` until the browser has fetched it (or reports failure).
#[derive(Clone, Debug)]
pub struct Script {
    pub inline: Option<String>,
    pub src: Option<Url>,
    pub key: String,
    pub text: Option<String>,
    pub failed: bool,
    /// Parsed from the element. The browser launches the helper after parsing,
    /// so deferred scripts are ordered after ordinary scripts and async scripts
    /// after those; async is not claimed to run at fetch completion time.
    pub defer: bool,
    pub asynchronous: bool,
    /// `<script type="module">`. Module scripts are deferred and evaluated by
    /// SpiderMonkey's own module linker, not as classic global code.
    pub module: bool,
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
        let module = doc.attr(index, "type").is_some_and(|value| value.trim().eq_ignore_ascii_case("module"));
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
                scripts.push(Script {
                    inline: None,
                    src: Some(url),
                    key,
                    text: None,
                    failed: false,
                    defer: doc.attr(index, "defer").is_some(),
                    asynchronous: doc.attr(index, "async").is_some(),
                    module,
                });
            }
        } else {
            let text = doc.text_content(index);
            if !text.trim().is_empty() && scripts.len() < 32 {
                // `defer`/`async` do not apply to inline classic scripts.
                scripts.push(Script {
                    inline: Some(text),
                    src: None,
                    key: String::new(),
                    text: None,
                    failed: false,
                    defer: false,
                    asynchronous: false,
                    module,
                });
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
pub fn driver(doc: &Document, scripts: &[Script], base: &str) -> Result<String, String> {
    let mut out = String::new();
    out.push_str("/* StoatOS document driver: generated, not a cached page result. */\n");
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
  if (node.tag === "canvas" && (name === "width" || name === "height") && node.ctx2d) node.ctx2d.__reset();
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
  // A textContent write replaces the children on the host too. Keep the
  // written value readable in the guest tree so repeated `textContent +=`
  // sees the previous write instead of restarting from the empty string.
  // Mirror the host's text-before-later-children order when a script appends
  // after a textContent write.
  var s = node.text || "";
  for (var i = 0; i < node.children.length; i++) s += __text(node.children[i]);
  return s;
}
function __setText(node, value) {
  if (!node) return;
  node.children = [];
  node.text = String(value);
  __emit("TEXT", node.id, __hex(value));
}
function __cssName(p) { return String(p).replace(/[A-Z]/g, function(c) { return "-" + c.toLowerCase(); }); }
function __styleValue(node, name) {
  var s = __attr(node, "style") || "";
  var key = __cssName(name).toLowerCase();
  var decls = s.split(";");
  for (var i = 0; i < decls.length; i++) {
    var at = decls[i].indexOf(":");
    if (at < 0) continue;
    if (decls[i].slice(0, at).trim().toLowerCase() === key) return decls[i].slice(at + 1).trim();
  }
  return "";
}
function __setStyle(node, name, value) {
  var key = __cssName(name).toLowerCase();
  var s = __attr(node, "style") || "";
  var decls = s.split(";"), out = [];
  var found = false;
  for (var i = 0; i < decls.length; i++) {
    var at = decls[i].indexOf(":");
    if (at < 0) { if (decls[i].trim()) out.push(decls[i].trim()); continue; }
    if (decls[i].slice(0, at).trim().toLowerCase() === key) {
      found = true;
      if (value !== "" && value != null) out.push(key + ": " + String(value));
    } else {
      out.push(decls[i].trim());
    }
  }
  if (!found && value !== "" && value != null) out.push(key + ": " + String(value));
  __setAttr(node, "style", out.join("; "));
  __emit("STYLE", node.id, key, __hex(value == null ? "" : value));
}
function __style(node) {
  var o = {
    getPropertyValue: function(k) { return __styleValue(node, k); },
    setProperty: function(k, v) { __setStyle(node, k, v); },
    removeProperty: function(k) { __setStyle(node, k, ""); },
    get cssText() { return __attr(node, "style") || ""; },
    set cssText(v) { __setAttr(node, "style", String(v)); }
  };
  // Inline style properties are open-ended: a page may set transform,
  // transition, box-shadow or a property added after this driver was written.
  // A Proxy keeps the real inline declaration in sync and emits one STYLE op.
  if (typeof Proxy !== "undefined") {
    return new Proxy(o, {
      get: function(target, prop) {
        if (typeof prop !== "string" || prop in target) return target[prop];
        return __styleValue(node, prop);
      },
      set: function(target, prop, value) {
        if (prop === "cssText") { __setAttr(node, "style", String(value)); return true; }
        __setStyle(node, String(prop), value);
        return true;
      }
    });
  }
  return o;
}
function __classList(node) {
  function get() { var c = __attr(node, "class"); return c ? String(c).split(/\s+/).filter(Boolean) : []; }
  function put(list) { __setAttr(node, "class", list.join(" ")); }
  return {
    get length() { return get().length; },
    item: function(i) { return get()[Number(i) | 0] || null; },
    contains: function(n) { return get().indexOf(String(n)) >= 0; },
    add: function(n) { var l = get(); n = String(n); if (l.indexOf(n) < 0) { l.push(n); put(l); __emit("CLASS", node.id, "add", __hex(n)); } },
    remove: function(n) { var l = get(); n = String(n); var at = l.indexOf(n); if (at >= 0) { l.splice(at, 1); put(l); __emit("CLASS", node.id, "remove", __hex(n)); } },
    toggle: function(n, force) {
      var has = this.contains(n);
      if (force === true) { if (!has) this.add(n); return true; }
      if (force === false) { if (has) this.remove(n); return false; }
      if (has) { this.remove(n); return false; }
      this.add(n); return true;
    },
    replace: function(oldName, newName) { if (!this.contains(oldName)) return false; this.remove(oldName); this.add(newName); return true; }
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
    get parentElement() { return n.parent ? __wrap(__byId[n.parent]) : null; },
    get firstChild() { return n.children.length ? __wrap(n.children[0]) : null; },
    get firstElementChild() { return __elementChild(n, false); },
    get lastElementChild() { return __elementChild(n, true); },
    get nextElementSibling() { return __sibling(n, 1); },
    get previousElementSibling() { return __sibling(n, -1); },
    get children() { return n.children.filter(function(c) { return c.tag !== "#text"; }).map(function(c) { return __wrap(c); }); },
    get childElementCount() { return n.children.filter(function(c) { return c.tag !== "#text"; }).length; },
    get dataset() { return __dataset(n); },
    get offsetTop() { return __rectOf(n).top; },
    get offsetLeft() { return __rectOf(n).left; },
    get offsetWidth() { return __rectOf(n).width; },
    get offsetHeight() { return __rectOf(n).height; },
    getBoundingClientRect: function() { return __rectOf(n); },
    querySelector: function(sel) { return __queryAll(n, sel, true); },
    querySelectorAll: function(sel) { return __queryAll(n, sel, false); },
    matches: function(sel) { return __matchesSelector(n, sel); },
    closest: function(sel) {
      var at = n;
      while (at && at.tag !== "#text") { if (__matchesSelector(at, sel)) return __wrap(at); at = at.parent ? __byId[at.parent] : null; }
      return null;
    },
    contains: function(other) { return !!(other && other.__raw && __isAncestor(n, other.__raw)); },
    appendChild: function(c) { return __wrap(__append(n, c && c.__raw)); },
    insertBefore: function(c, before) { return __wrap(__append(n, c && c.__raw, before && before.__raw)); },
    removeChild: function(c) { if (c && c.__raw) __removeNode(c.__raw); return c; },
    remove: function() { __removeNode(n); },
    setAttribute: function(k, v) { __setAttr(n, String(k), v); },
    getAttribute: function(k) { var v = __attr(n, String(k)); return v == null ? null : v; },
    hasAttribute: function(k) { return __attr(n, String(k)) != null; },
    removeAttribute: function(k) { delete n.attrs[String(k)]; __emit("ATTR", n.id, __hex(String(k)), __hex("")); },
    addEventListener: function(t, f, o) { __listen(n.id, String(t), f, o); },
    removeEventListener: function(t, f, o) { __unlisten(n.id, String(t), f, o); },
    dispatchEvent: function(e) { return __dispatchTo(n.id, e); },
    get classList() { return __classList(n); },
    get style() { return __style(n); },
    __raw: n
  };
  if (n.tag === "canvas") __canvasElement(n, w);
  if (n.tag === "audio" || n.tag === "video") __mediaElement(n, w);
  n.wrapped = w;
  return w;
}
// ------------------------------------------------------------- media elements
// The browser owns the decoded stream and its clock. The element surface stays
// here so page code sees the usual properties and events; play/pause crosses
// the protocol, never a host audio call.
function __mediaElement(node, element) {
  var state = {ready: false, paused: true, duration: 0, time: 0, volume: 1, muted: false, loop: false, ended: false};
  node.__media = state;
  function emit(command, value) { __emit("MD", node.id, command, __hex(value == null ? "" : String(value))); }
  element.play = function() {
    state.paused = false;
    state.ended = false;
    emit("play", "");
    return Promise.resolve();
  };
  element.pause = function() { state.paused = true; emit("pause", ""); };
  element.load = function() { state.ready = false; state.time = 0; state.ended = false; emit("load", ""); };
  Object.defineProperty(element, "src", {
    get: function() { return __attr(node, "src") || ""; },
    set: function(value) { __setAttr(node, "src", String(value)); state.ready = false; state.time = 0; }
  });
  Object.defineProperty(element, "currentSrc", {get: function() { return __attr(node, "src") || ""; }});
  Object.defineProperty(element, "paused", {get: function() { return state.paused; }});
  Object.defineProperty(element, "ended", {get: function() { return state.ended; }});
  Object.defineProperty(element, "readyState", {get: function() { return state.ready ? 4 : 0; }});
  Object.defineProperty(element, "duration", {get: function() { return state.ready ? state.duration : NaN; }});
  Object.defineProperty(element, "currentTime", {
    get: function() { return state.time; },
    set: function(value) { var ms = Math.max(0, Math.round(Number(value) * 1000) || 0); state.time = ms / 1000; emit("time", ms); }
  });
  Object.defineProperty(element, "volume", {
    get: function() { return state.volume; },
    set: function(value) { var v = Math.max(0, Math.min(1, Number(value))); if (!isFinite(v)) return; state.volume = v; emit("volume", Math.round(v * 100)); }
  });
  Object.defineProperty(element, "muted", {
    get: function() { return state.muted; },
    set: function(value) { state.muted = !!value; emit("mute", state.muted ? "1" : "0"); }
  });
  Object.defineProperty(element, "loop", {
    get: function() { return state.loop; },
    set: function(value) { state.loop = !!value; emit("loop", state.loop ? "1" : "0"); }
  });
  Object.defineProperty(element, "autoplay", {
    get: function() { return __attr(node, "autoplay") != null; },
    set: function(value) { __setAttr(node, "autoplay", value ? "" : ""); if (value) emit("play", ""); }
  });
}
function __mediaEvent(id, kind, a, b, c, d, e) {
  var node = __byId[String(id)];
  var state = node && node.__media;
  if (!state) return;
  var element = node.wrapped || __wrap(node);
  if (kind === "ready") {
    state.ready = Number(a) > 0;
    state.duration = (Number(a) || 0) / 1000;
    state.paused = b === "1";
    state.muted = c === "1";
    state.volume = Number(d) >= 0 ? Number(d) / 100 : state.volume;
    state.time = 0;
    if (state.ready) {
      __dispatchTo(node.id, __event("loadedmetadata", {bubbles: false}));
      __dispatchTo(node.id, __event("durationchange", {bubbles: false}));
      __dispatchTo(node.id, __event("canplay", {bubbles: false}));
      if (!state.paused) {
        __dispatchTo(node.id, __event("play", {bubbles: false}));
        __dispatchTo(node.id, __event("playing", {bubbles: false}));
      }
    }
  } else if (kind === "state") {
    var wasPaused = state.paused;
    state.paused = a === "1";
    state.time = (Number(b) || 0) / 1000;
    state.duration = (Number(c) || 0) / 1000;
    state.volume = (Number(d) || 0) / 100;
    state.muted = e === "1";
    if (wasPaused !== state.paused) {
      __dispatchTo(node.id, __event(state.paused ? "pause" : "play", {bubbles: false}));
      if (!state.paused) __dispatchTo(node.id, __event("playing", {bubbles: false}));
    }
  } else if (kind === "ended") {
    state.ended = true;
    state.paused = true;
    __dispatchTo(node.id, __event("ended", {bubbles: false}));
  }
}

// ---------------------------------------------------------------- HTML canvas
// The shell records 2D context calls over the protocol; the browser applies
// them to a real backing store with its own rasteriser, fonts and PNG encoder.
// `getContext` returns the software WebGL 1 context for "webgl"/"experimental-webgl";
// WebGL2 and WebGPU remain null.
function __canvasDim(node, name, fallback) {
  var raw = __attr(node, name);
  if (raw == null) return fallback;
  var value = parseInt(String(raw), 10);
  return isFinite(value) && value >= 0 ? value : fallback;
}
function __canvasSize(node) {
  return [__canvasDim(node, "width", 300), __canvasDim(node, "height", 150)];
}
function __packColor(r, g, b, a) {
  function clamp(v) { return Math.max(0, Math.min(255, Math.round(Number(v) || 0))); }
  return (((clamp(a) & 255) << 24) | ((clamp(r) & 255) << 16) | ((clamp(g) & 255) << 8) | (clamp(b) & 255)) >>> 0;
}
function __hex8(value) {
  var s = (Number(value) >>> 0).toString(16);
  while (s.length < 8) s = "0" + s;
  return s;
}
var __namedColors = {transparent: 0, black: 0xff000000, white: 0xffffffff, red: 0xffff0000, green: 0xff008000, blue: 0xff0000ff, yellow: 0xffffff00, orange: 0xffffa500, purple: 0xff800080, magenta: 0xffff00ff, fuchsia: 0xffff00ff, cyan: 0xff00ffff, aqua: 0xff00ffff, gray: 0xff808080, grey: 0xff808080, silver: 0xffc0c0c0, maroon: 0xff800000, olive: 0xff808000, lime: 0xff00ff00, navy: 0xff000080, teal: 0xff008080};
function __parseColor(value) {
  if (value && typeof value === "object" && value.__gradient) return value;
  var s = String(value == null ? "" : value).trim().toLowerCase();
  if (Object.prototype.hasOwnProperty.call(__namedColors, s)) return __namedColors[s] >>> 0;
  if (s.charAt(0) === "#") {
    var h = s.slice(1);
    if (/^[0-9a-f]{3}$/.test(h)) h = h.charAt(0) + h.charAt(0) + h.charAt(1) + h.charAt(1) + h.charAt(2) + h.charAt(2);
    if (/^[0-9a-f]{6}$/.test(h)) return (0xff000000 | parseInt(h, 16)) >>> 0;
    if (/^[0-9a-f]{8}$/.test(h)) return ((parseInt(h.slice(6, 8), 16) << 24) | parseInt(h.slice(0, 6), 16)) >>> 0;
    return null;
  }
  var m = /^rgba?\(([^)]*)\)$/.exec(s);
  if (!m) return null;
  var parts = m[1].split(/[,\s\/]+/).filter(function(part) { return part.length > 0; });
  if (parts.length < 3) return null;
  function component(text) {
    if (text.charAt(text.length - 1) === "%") return Number(text.slice(0, -1)) * 2.55;
    return Number(text);
  }
  var r = component(parts[0]), g = component(parts[1]), b = component(parts[2]);
  var a = parts.length > 3 ? Number(parts[3]) * 255 : 255;
  if (!isFinite(r) || !isFinite(g) || !isFinite(b) || !isFinite(a)) return null;
  return __packColor(r, g, b, a);
}
function __paintArgs(paint) {
  if (paint && typeof paint === "object" && paint.__gradient) {
    var out = ["g", paint.kind];
    for (var i = 0; i < paint.coords.length; i++) out.push(paint.coords[i]);
    out.push(paint.stops.length);
    for (i = 0; i < paint.stops.length; i++) { out.push(paint.stops[i][0]); out.push(__hex8(paint.stops[i][1])); }
    return out;
  }
  return ["s", __hex8(paint)];
}
function __canvasEmit(ctx, command) {
  var line = ["CV", ctx.__id, command];
  for (var i = 2; i < arguments.length; i++) line.push(String(arguments[i]));
  __emit.apply(null, line);
}
function __gradient(ctx, kind, coords) {
  return {
    __gradient: true, kind: kind, coords: coords, stops: [],
    addColorStop: function(offset, color) {
      var value = Number(offset), parsed = __parseColor(color);
      if (!isFinite(value) || parsed == null || (parsed && parsed.__gradient)) return;
      this.stops.push([Math.max(0, Math.min(1, value)), parsed]);
      this.stops.sort(function(a, b) { return a[0] - b[0]; });
      if (ctx.__fill === this) ctx.__emitFill();
      if (ctx.__stroke === this) ctx.__emitStroke();
    }
  };
}
function __canvasElement(node, element) {
  function setDimension(name, value) {
    var size = Math.max(0, Math.floor(Number(value) || 0));
    __setAttr(node, name, String(size));
  }
  Object.defineProperty(element, "width", {
    configurable: true,
    get: function() { return __canvasDim(node, "width", 300); },
    set: function(value) { setDimension("width", value); }
  });
  Object.defineProperty(element, "height", {
    configurable: true,
    get: function() { return __canvasDim(node, "height", 150); },
    set: function(value) { setDimension("height", value); }
  });
  element.getContext = function(kind) {
    var name = String(kind).toLowerCase();
    if (name === "2d") return __canvas2d(node);
    if (name === "webgl" || name === "experimental-webgl") return __webglContext(node);
    return null;
  };
}
function __canvas2d(node) {
  if (node.ctx2d) return node.ctx2d;
  var size = __canvasSize(node);
  __canvasEmit({ __id: node.id }, "open", size[0], size[1]);
  var st = {fill: 0xff000000, stroke: 0xff000000, lineWidth: 1, alpha: 1, cap: "butt", join: "miter",
            fontPx: 10, bold: false, mono: false, align: "start", baseline: "alphabetic",
            matrix: [1, 0, 0, 1, 0, 0]};
  var stack = [];
  function num(value) { var v = Number(value); return isFinite(v) ? v : 0; }
  function mul(a, b) {
    return [a[0]*b[0]+a[2]*b[1], a[1]*b[0]+a[3]*b[1], a[0]*b[2]+a[2]*b[3], a[1]*b[2]+a[3]*b[3],
            a[0]*b[4]+a[2]*b[5]+a[4], a[1]*b[4]+a[3]*b[5]+a[5]];
  }
  function matrix() { return [st.matrix[0], st.matrix[1], st.matrix[2], st.matrix[3], st.matrix[4], st.matrix[5]]; }
  // Pixel reads are answered by the browser process. A tainted canvas is refused
  // there with `C|!<hex message>`; turn that into a DOMException-shaped
  // SecurityError. There is no client-side copy of the pixels to fall back to.
  function __canvasReply(command) {
    var reply = String(__ask("canvas", command));
    if (reply.charAt(0) === "C" && reply.charAt(2) === "!") {
      var error = new Error(__unhex(reply.slice(3)));
      error.name = "SecurityError";
      throw error;
    }
    return reply;
  }
  var ctx = {canvas: __wrap(node), __id: node.id, __fill: st.fill, __stroke: st.stroke,
             createLinearGradient: function(x0, y0, x1, y1) { return __gradient(ctx, "l", [num(x0), num(y0), num(x1), num(y1)]); },
             createRadialGradient: function(x0, y0, r0, x1, y1, r1) { return __gradient(ctx, "r", [num(x0), num(y0), num(r0), num(x1), num(y1), num(r1)]); },
             beginPath: function() { __canvasEmit(ctx, "bp"); },
             moveTo: function(x, y) { __canvasEmit(ctx, "mt", num(x), num(y)); },
             lineTo: function(x, y) { __canvasEmit(ctx, "lt", num(x), num(y)); },
             rect: function(x, y, w, h) { __canvasEmit(ctx, "rect", num(x), num(y), num(w), num(h)); },
             arc: function(x, y, r, start, end, ccw) { __canvasEmit(ctx, "arc", num(x), num(y), num(r), num(start), num(end), ccw ? 1 : 0); },
             closePath: function() { __canvasEmit(ctx, "cp"); },
             fill: function() { __canvasEmit(ctx, "fill"); },
             stroke: function() { __canvasEmit(ctx, "stroke"); },
             fillRect: function(x, y, w, h) { __canvasEmit(ctx, "frect", num(x), num(y), num(w), num(h)); },
             strokeRect: function(x, y, w, h) { __canvasEmit(ctx, "srect", num(x), num(y), num(w), num(h)); },
             clearRect: function(x, y, w, h) { __canvasEmit(ctx, "crect", num(x), num(y), num(w), num(h)); },
             translate: function(x, y) { st.matrix = mul(st.matrix, [1, 0, 0, 1, num(x), num(y)]); __canvasEmit(ctx, "trans", matrix()[0], matrix()[1], matrix()[2], matrix()[3], matrix()[4], matrix()[5]); },
             scale: function(x, y) { st.matrix = mul(st.matrix, [num(x), 0, 0, num(y), 0, 0]); __canvasEmit(ctx, "trans", matrix()[0], matrix()[1], matrix()[2], matrix()[3], matrix()[4], matrix()[5]); },
             rotate: function(angle) { var c = Math.cos(num(angle)), s = Math.sin(num(angle)); st.matrix = mul(st.matrix, [c, s, -s, c, 0, 0]); __canvasEmit(ctx, "trans", matrix()[0], matrix()[1], matrix()[2], matrix()[3], matrix()[4], matrix()[5]); },
             transform: function(a, b, c, d, e, f) { st.matrix = mul(st.matrix, [num(a), num(b), num(c), num(d), num(e), num(f)]); __canvasEmit(ctx, "trans", matrix()[0], matrix()[1], matrix()[2], matrix()[3], matrix()[4], matrix()[5]); },
             setTransform: function(a, b, c, d, e, f) { st.matrix = [num(a), num(b), num(c), num(d), num(e), num(f)]; __canvasEmit(ctx, "trans", matrix()[0], matrix()[1], matrix()[2], matrix()[3], matrix()[4], matrix()[5]); },
             resetTransform: function() { st.matrix = [1, 0, 0, 1, 0, 0]; __canvasEmit(ctx, "trans", 1, 0, 0, 1, 0, 0); },
             save: function() { stack.push({fill: st.fill, stroke: st.stroke, lineWidth: st.lineWidth, alpha: st.alpha, cap: st.cap, join: st.join, fontPx: st.fontPx, bold: st.bold, mono: st.mono, align: st.align, baseline: st.baseline, matrix: st.matrix.slice()}); __canvasEmit(ctx, "save"); },
             restore: function() { if (!stack.length) return; var saved = stack.pop(); for (var key in saved) st[key] = saved[key]; __canvasEmit(ctx, "restore"); },
             fillText: function(text, x, y) { __canvasEmit(ctx, "text", __hex(String(text)), num(x), num(y)); },
             strokeText: function(text, x, y) { __canvasEmit(ctx, "stext", __hex(String(text)), num(x), num(y)); },
             measureText: function(text) {
               var reply = __canvasReply(ctx.__id + "|measure|" + __hex(String(text)));
               return {width: Number(reply.slice(2)) || 0};
             },
             drawImage: function(image) {
               var raw = image && image.__raw;
               // Image elements and canvases are both valid sources. The browser
               // decides cleanliness from the source's recorded provenance and
               // propagates a tainted canvas's taint onward.
               if (!raw || (raw.tag !== "img" && raw.tag !== "canvas")) throw new TypeError("drawImage needs an image or canvas element");
               var a = arguments, sx = -1, sy = -1, sw = -1, sh = -1, dx, dy, dw = -1, dh = -1;
               if (a.length === 3) { dx = num(a[1]); dy = num(a[2]); }
               else if (a.length === 5) { dx = num(a[1]); dy = num(a[2]); dw = num(a[3]); dh = num(a[4]); }
               else if (a.length >= 9) { sx = num(a[1]); sy = num(a[2]); sw = num(a[3]); sh = num(a[4]); dx = num(a[5]); dy = num(a[6]); dw = num(a[7]); dh = num(a[8]); }
               else return;
               __canvasEmit(ctx, "di", raw.id, sx, sy, sw, sh, dx, dy, dw, dh);
             },
             createImageData: function(width, height) {
               var w = Math.max(0, Math.floor(num(width))), h = Math.max(0, Math.floor(num(height)));
               return {width: w, height: h, data: new Uint8ClampedArray(w * h * 4)};
             },
             getImageData: function(x, y, width, height) {
               var sx = Math.floor(num(x)), sy = Math.floor(num(y));
               var w = Math.max(0, Math.floor(num(width))), h = Math.max(0, Math.floor(num(height)));
               var data = new Uint8ClampedArray(w * h * 4);
               for (var row = 0; row < h; row++) {
                 var reply = __canvasReply(ctx.__id + "|row|" + sx + "|" + (sy + row) + "|" + w);
                 var hex = reply.charAt(0) === "C" ? reply.slice(2) : "";
                 for (var i = 0; i < w * 4; i++) data[row * w * 4 + i] = parseInt(hex.substr(i * 2, 2), 16) || 0;
               }
               return {width: w, height: h, data: data};
             },
             putImageData: function(image, dx, dy) {
               if (!image || !image.data) return;
               var w = Math.floor(num(image.width)), h = Math.floor(num(image.height));
               for (var row = 0; row < h; row++) {
                 var hex = "";
                 for (var i = 0; i < w * 4; i++) { var v = image.data[row * w * 4 + i] & 255; hex += (v < 16 ? "0" : "") + v.toString(16); }
                 __canvasEmit(ctx, "pr", Math.floor(num(dx)), Math.floor(num(dy)) + row, w, hex);
               }
             },
             toDataURL: function(type) {
               var size = Number(__canvasReply(ctx.__id + "|pngsize").slice(2)) || 0;
               var bytes = "";
               for (var offset = 0; offset < size; offset += 2048) {
                 var reply = __canvasReply(ctx.__id + "|pngchunk|" + offset);
                 var hex = reply.charAt(0) === "C" ? reply.slice(2) : "";
                 for (var i = 0; i + 1 < hex.length; i += 2) bytes += String.fromCharCode(parseInt(hex.substr(i, 2), 16));
               }
               return "data:" + (type || "image/png") + ";base64," + __base64(bytes);
             }
  };
  ctx.__emitFill = function() { var paint = __paintArgs(st.fill); __canvasEmit.apply(null, [ctx, "fs"].concat(paint)); ctx.__fill = st.fill; };
  ctx.__emitStroke = function() { var paint = __paintArgs(st.stroke); __canvasEmit.apply(null, [ctx, "ss"].concat(paint)); ctx.__stroke = st.stroke; };
  ctx.__reset = function() {
    st.fill = 0xff000000; st.stroke = 0xff000000; st.lineWidth = 1; st.alpha = 1;
    st.cap = "butt"; st.join = "miter"; st.fontPx = 10; st.bold = false; st.mono = false;
    st.align = "start"; st.baseline = "alphabetic"; st.matrix = [1, 0, 0, 1, 0, 0]; stack = [];
    ctx.__emitFill(); ctx.__emitStroke();
    __canvasEmit(ctx, "lw", 1); __canvasEmit(ctx, "alpha", 1); __canvasEmit(ctx, "cap", "butt"); __canvasEmit(ctx, "join", "miter");
    __canvasEmit(ctx, "font", 10, 0, 0); __canvasEmit(ctx, "ta", "left"); __canvasEmit(ctx, "tb", "alphabetic"); __canvasEmit(ctx, "trans", 1, 0, 0, 1, 0, 0);
  };
  Object.defineProperty(ctx, "fillStyle", {configurable: true,
    get: function() { return st.fill && st.fill.__gradient ? st.fill : "#" + __hex8(st.fill).slice(2); },
    set: function(value) { var parsed = __parseColor(value); if (parsed == null) return; st.fill = parsed; ctx.__emitFill(); }});
  Object.defineProperty(ctx, "strokeStyle", {configurable: true,
    get: function() { return st.stroke && st.stroke.__gradient ? st.stroke : "#" + __hex8(st.stroke).slice(2); },
    set: function(value) { var parsed = __parseColor(value); if (parsed == null) return; st.stroke = parsed; ctx.__emitStroke(); }});
  Object.defineProperty(ctx, "lineWidth", {configurable: true,
    get: function() { return st.lineWidth; },
    set: function(value) { var v = num(value); if (!(v > 0)) return; st.lineWidth = v; __canvasEmit(ctx, "lw", v); }});
  Object.defineProperty(ctx, "globalAlpha", {configurable: true,
    get: function() { return st.alpha; },
    set: function(value) { var v = num(value); if (v < 0 || v > 1) return; st.alpha = v; __canvasEmit(ctx, "alpha", v); }});
  Object.defineProperty(ctx, "lineCap", {configurable: true,
    get: function() { return st.cap; },
    set: function(value) { var v = String(value); if (["butt", "round", "square"].indexOf(v) < 0) return; st.cap = v; __canvasEmit(ctx, "cap", v); }});
  Object.defineProperty(ctx, "lineJoin", {configurable: true,
    get: function() { return st.join; },
    set: function(value) { var v = String(value); if (["miter", "round", "bevel"].indexOf(v) < 0) return; st.join = v; __canvasEmit(ctx, "join", v); }});
  Object.defineProperty(ctx, "font", {configurable: true,
    get: function() { return (st.bold ? "bold " : "") + st.fontPx + "px " + (st.mono ? "monospace" : "sans-serif"); },
    set: function(value) { var s = String(value); var m = /(\d+(?:\.\d+)?)\s*px/.exec(s); if (!m) return; st.fontPx = Math.max(1, Math.round(Number(m[1]))); st.bold = /bold/i.test(s); st.mono = /mono/i.test(s); __canvasEmit(ctx, "font", st.fontPx, st.bold ? 1 : 0, st.mono ? 1 : 0); }});
  Object.defineProperty(ctx, "textAlign", {configurable: true,
    get: function() { return st.align; },
    set: function(value) { var v = String(value); if (["start", "end", "left", "right", "center"].indexOf(v) < 0) return; st.align = v; __canvasEmit(ctx, "ta", v); }});
  Object.defineProperty(ctx, "textBaseline", {configurable: true,
    get: function() { return st.baseline; },
    set: function(value) { var v = String(value); if (["alphabetic", "top", "middle", "bottom"].indexOf(v) < 0) return; st.baseline = v; __canvasEmit(ctx, "tb", v); }});
  node.ctx2d = ctx;
  return ctx;
}
function __base64(binary) {
  var chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  var out = "";
  for (var i = 0; i < binary.length; i += 3) {
    var a = binary.charCodeAt(i) || 0, b = binary.charCodeAt(i + 1) || 0, c = binary.charCodeAt(i + 2) || 0;
    out += chars.charAt(a >> 2);
    out += chars.charAt(((a & 3) << 4) | (b >> 4));
    out += i + 1 < binary.length ? chars.charAt(((b & 15) << 2) | (c >> 6)) : "=";
    out += i + 2 < binary.length ? chars.charAt(c & 63) : "=";
  }
  return out;
}
var __listeners = Object.create(null);
var __timers = [];
var __nextTimer = 1;
var __clock = 0;
var __announcedWake = null;
function __eventTarget(id) { return String(id) === "0" ? document : __wrap(__byId[String(id)]); }
function __listen(target, type, fn, options) {
  if (typeof fn !== "function") return;
  var capture = options === true || !!(options && options.capture);
  var once = !!(options && options.once);
  var id = String(target);
  var byType = __listeners[id] || (__listeners[id] = Object.create(null));
  var list = byType[type] || (byType[type] = []);
  for (var i = 0; i < list.length; i++) if (list[i].fn === fn && list[i].capture === capture) return;
  list.push({fn: fn, capture: capture, once: once});
}
function __unlisten(target, type, fn, options) {
  var id = String(target);
  var byType = __listeners[id];
  if (!byType || !byType[type]) return;
  var capture = options === true || !!(options && options.capture);
  byType[type] = byType[type].filter(function(e) { return !(e.fn === fn && e.capture === capture); });
}
function __event(type, init) {
  init = init || {};
  var e = {type: String(type), bubbles: !!init.bubbles, cancelable: !!init.cancelable,
           defaultPrevented: false, target: null, currentTarget: null, _stop: false, _stopNow: false};
  e.preventDefault = function() { if (e.cancelable) e.defaultPrevented = true; };
  e.stopPropagation = function() { e._stop = true; };
  e.stopImmediatePropagation = function() { e._stop = true; e._stopNow = true; };
  return e;
}
function __fire(id, e, capture) {
  var byType = __listeners[id];
  var list = byType && byType[e.type];
  if (!list || !list.length) return true;
  var copy = list.slice();
  for (var i = 0; i < copy.length; i++) {
    var entry = copy[i];
    if (entry.capture !== capture) continue;
    if (entry.once) __unlisten(id, e.type, entry.fn, entry.capture);
    e.currentTarget = __eventTarget(id);
    try { entry.fn.call(e.currentTarget, e); }
    catch (error) { __error(error, "listener " + e.type + "@" + id); }
    if (e._stopNow) return false;
  }
  return true;
}
function __dispatchTo(targetId, e) {
  var raw = __byId[String(targetId)];
  if (!raw) return false;
  var path = [];
  var at = raw;
  while (at) { path.push(at.id); at = at.parent ? __byId[at.parent] : null; }
  e.target = __eventTarget(targetId);
  var i;
  for (i = path.length - 1; i >= 1; i--) if (!__fire(path[i], e, true) || e._stop) break;
  if (!e._stop) {
    // stopPropagation during the target's capture listener must not suppress
    // the other listeners on the same target; only later nodes are skipped.
    if (!__fire(path[0], e, true)) { e.currentTarget = null; return !e.defaultPrevented; }
    __fire(path[0], e, false);
    if (e.bubbles && !e._stop) {
      for (i = 1; i < path.length; i++) if (!__fire(path[i], e, false) || e._stop) break;
    }
  }
  e.currentTarget = null;
  return !e.defaultPrevented;
}
function __dispatchInput(type, targetId, key, x, y) {
  var e = __event(type, {bubbles: true, cancelable: true});
  if (key) e.key = key;
  if (x !== undefined) { e.clientX = Number(x) || 0; e.clientY = Number(y) || 0; }
  return __dispatchTo(targetId, e);
}
function __drain() {
  try { if (typeof drainJobQueue === "function") drainJobQueue(); }
  catch (error) { __error(error, "microtask"); }
}
function __timerDeadline() {
  var best = null;
  for (var i = 0; i < __timers.length; i++) {
    var t = __timers[i];
    if (t.cancelled) continue;
    if (best === null || t.due < best) best = t.due;
  }
  return best;
}
function __announceWake() {
  var deadline = __timerDeadline();
  if (deadline === __announcedWake) return;
  __announcedWake = deadline;
  __emit("WAKE", deadline === null ? "" : String(deadline));
}
function __schedule(fn, delay, repeat, args) {
  if (typeof fn !== "function") return 0;
  delay = Number(delay);
  if (!isFinite(delay) || delay < 0) delay = 0;
  var id = __nextTimer++;
  __timers.push({id: id, fn: fn, due: __clock + delay, interval: repeat ? Math.max(1, delay) : 0, args: args, cancelled: false});
  __announceWake();
  return id;
}
function setTimeout(fn, delay) { return __schedule(fn, delay, false, Array.prototype.slice.call(arguments, 2)); }
function setInterval(fn, delay) { return __schedule(fn, delay, true, Array.prototype.slice.call(arguments, 2)); }
function clearTimeout(id) {
  for (var i = 0; i < __timers.length; i++) if (__timers[i].id === Number(id)) __timers[i].cancelled = true;
  __announceWake();
}
function clearInterval(id) { clearTimeout(id); }
function queueMicrotask(fn) { if (typeof fn === "function") Promise.resolve().then(fn); }
function __runDue() {
  var ran = 0;
  while (ran < 64) {
    var best = null;
    for (var i = 0; i < __timers.length; i++) {
      var t = __timers[i];
      if (!t.cancelled && t.due <= __clock && (best === null || t.due < best.due)) best = t;
    }
    if (!best) break;
    if (best.interval) best.due = __clock + best.interval;
    else best.cancelled = true;
    try { best.fn.apply(null, best.args); }
    catch (error) { __error(error, "timer " + best.id); }
    __drain();
    ran++;
  }
  __timers = __timers.filter(function(t) { return !t.cancelled; });
  __announceWake();
}
function __startupEvents() {
  __drain();
  __dispatchTo("0", __event("DOMContentLoaded", {bubbles: true}));
  __dispatchTo("0", __event("load", {bubbles: false}));
  __drain();
}
function __command(line) {
  var parts = String(line).split("|");
  if (parts[0] === "T") {
    var next = Number(parts[1]);
    if (isFinite(next) && next >= 0) __clock = next;
    __runDue();
  } else if (parts[0] === "E") {
    var kind = parts[1] || "click";
    var target = parts[2] || "0";
    var key = __unhex(parts[3] || "");
    var eventNow = Number(parts[6]);
    if (isFinite(eventNow) && eventNow >= 0) __clock = eventNow;
    __dispatchInput(kind, target, key, parts[4], parts[5]);
    __drain();
    __runDue();
  } else if (parts[0] === "F") {
    __frame(Number(parts[1]));
  } else if (parts[0] === "H") {
    __fetchHead(parts[1], Number(parts[2]) || 0, __unhex(parts[3] || ""), __unhex(parts[4] || ""), parts[5] === "1");
    __drain();
  } else if (parts[0] === "C") {
    __fetchChunk(parts[1], __unhexBytes(parts[2] || ""));
    __drain();
  } else if (parts[0] === "Z") {
    __fetchEnd(parts[1]);
    __drain();
  } else if (parts[0] === "X") {
    __fetchError(parts[1], __unhex(parts[2] || ""));
    __drain();
  } else if (parts[0] === "W") {
    __wsEvent(parts[1], parts[2], parts[3], parts[4]);
    __drain();
  } else if (parts[0] === "M") {
    __mediaEvent(parts[1], parts[2], parts[3], parts[4], parts[5], parts[6], parts[7]);
    __drain();
  } else if (parts[0] === "Q") {
    return false;
  }
  return true;
}
// --------------------------------------------------------------- ES modules
// A static module script is deferred until the document has parsed. The
// browser fetches each module over its own HTTP/TLS stack; the shell parses it
// with SpiderMonkey's parseModule and links it with the engine's own
// ModuleLink and ModuleEvaluate. Only import specifiers are rewritten to
// private registry keys: module bodies are otherwise executed unchanged.
var __moduleRoots = [];
var __moduleMap = Object.create(null);
var __moduleQueue = [];
var __moduleActive = 0;
var __moduleFinal = false;
var __moduleNextKey = 0;

function __moduleResolve(base, spec) {
  var reply = __ask("resolve", __hex(base) + "|" + __hex(spec));
  if (reply.charAt(0) === "U" && reply.charAt(2) === "1") return __unhex(reply.slice(4));
  return null;
}

// Tokens are only needed to locate import/export specifier strings. Strings,
// comments, templates and regular-expression literals are skipped so a word
// inside them cannot be mistaken for a declaration.
function __moduleTokens(source) {
  var out = [], i = 0, n = source.length;
  function last() { return out.length ? out[out.length - 1] : null; }
  function regexOk() {
    var p = last();
    if (!p) return true;
    if (p.type === "id") return /^(return|typeof|instanceof|in|of|new|delete|void|case|do|else|yield|await)$/.test(p.value);
    if (p.type === "punct") return "([{,;:=!?&|+-*%^~<>".indexOf(p.value) >= 0;
    return false;
  }
  while (i < n) {
    var c = source.charAt(i);
    if (c === " " || c === "\t" || c === "\r" || c === "\n") { i++; continue; }
    if (c === "/" && source.charAt(i + 1) === "/") { i += 2; while (i < n && source.charAt(i) !== "\n") i++; continue; }
    if (c === "/" && source.charAt(i + 1) === "*") { i += 2; while (i + 1 < n && !(source.charAt(i) === "*" && source.charAt(i + 1) === "/")) i++; i = Math.min(n, i + 2); continue; }
    if (c === '"' || c === "'") {
      var ss = i, quote = c; i++;
      while (i < n) { var d = source.charAt(i); if (d === "\\") { i += 2; continue; } i++; if (d === quote) break; }
      out.push({type: "str", value: source.slice(ss + 1, i - 1), start: ss, end: i});
      continue;
    }
    if (c === "`") {
      var ts = i; i++;
      while (i < n) {
        var t = source.charAt(i);
        if (t === "\\") { i += 2; continue; }
        if (t === "`") { i++; break; }
        if (t === "$" && source.charAt(i + 1) === "{") {
          i += 2;
          var depth = 1;
          while (i < n && depth > 0) {
            var e = source.charAt(i);
            if (e === "`") {
              i++;
              while (i < n) { var f = source.charAt(i); if (f === "\\") { i += 2; continue; } i++; if (f === "`") break; }
              continue;
            }
            if (e === '"' || e === "'") {
              var qq = e; i++;
              while (i < n) { var g = source.charAt(i); if (g === "\\") { i += 2; continue; } i++; if (g === qq) break; }
              continue;
            }
            if (e === "{") depth++;
            else if (e === "}") depth--;
            i++;
          }
          continue;
        }
        i++;
      }
      out.push({type: "tpl", start: ts, end: i});
      continue;
    }
    if (c === "/" && regexOk()) {
      var rs = i; i++;
      var inClass = false;
      while (i < n) {
        var r = source.charAt(i);
        if (r === "\\") { i += 2; continue; }
        if (r === "[") inClass = true;
        else if (r === "]") inClass = false;
        else if (r === "/" && !inClass) { i++; break; }
        else if (r === "\n") break;
        i++;
      }
      while (i < n && /[a-z]/.test(source.charAt(i))) i++;
      out.push({type: "regex", start: rs, end: i});
      continue;
    }
    if (/[A-Za-z_$]/.test(c)) {
      var is = i; i++;
      while (i < n && /[A-Za-z0-9_$]/.test(source.charAt(i))) i++;
      out.push({type: "id", value: source.slice(is, i), start: is, end: i});
      continue;
    }
    out.push({type: "punct", value: c, start: i, end: i + 1});
    i++;
  }
  return out;
}

function __moduleSpecifiers(source) {
  var tokens = __moduleTokens(source), found = [];
  for (var i = 0; i < tokens.length; i++) {
    var t = tokens[i];
    if (t.type !== "id" || (t.value !== "import" && t.value !== "export")) continue;
    var next = tokens[i + 1];
    if (!next) continue;
    if (t.value === "import" && next.type === "punct" && (next.value === "." || next.value === "(")) continue;
    var depth = 0;
    for (var j = i + 1; j < tokens.length && j < i + 400; j++) {
      var u = tokens[j];
      if (u.type === "punct") {
        if (u.value === "{" || u.value === "(" || u.value === "[") depth++;
        else if (u.value === "}" || u.value === ")" || u.value === "]") { if (depth > 0) depth--; }
        else if (u.value === ";" && depth === 0) break;
      }
      if (u.type === "str") {
        if ((t.value === "import" && j === i + 1) || (tokens[j - 1].type === "id" && tokens[j - 1].value === "from")) {
          found.push({spec: u.value, start: u.start, end: u.end});
        }
        break;
      }
    }
  }
  return found;
}

function __moduleRewrite(source, specs, keys) {
  specs.sort(function(a, b) { return a.start - b.start; });
  var out = "", at = 0;
  for (var i = 0; i < specs.length; i++) {
    var key = keys[specs[i].spec];
    if (!key) continue;
    out += source.slice(at, specs[i].start) + '"' + key + '"';
    at = specs[i].end;
  }
  return out + source.slice(at);
}

function __moduleAdd(url, base, source, failed, error) {
  if (__moduleMap[url]) return __moduleMap[url];
  var entry = {url: url, base: base || url, source: source == null ? null : source, failed: !!failed,
               error: error || "", scanned: false, specs: [], deps: Object.create(null), key: "", module: null, fetching: false};
  __moduleMap[url] = entry;
  if (!entry.failed && entry.source == null) __moduleQueue.push(entry);
  return entry;
}

function __modulePump() {
  for (var i = 0; i < __moduleQueue.length && __moduleActive < 4; i++) {
    var entry = __moduleQueue[i];
    if (entry.fetching || entry.failed || entry.source != null) continue;
    entry.fetching = true;
    __moduleActive++;
    (function(item) {
      fetch(item.url).then(function(response) {
        if (!response.ok) throw new Error("HTTP " + response.status);
        return response.text();
      }).then(function(text) {
        item.source = text; item.fetching = false; __moduleActive--;
        __drain(); __moduleAdvance();
      }, function(error) {
        item.failed = true; item.fetching = false;
        item.error = String(error && error.message ? error.message : error);
        __moduleActive--;
        __moduleReport(item.url, item.error);
        __drain(); __moduleAdvance();
      });
    })(entry);
  }
}

function __moduleAdvance() {
  if (__moduleFinal) return;
  var progress = true;
  while (progress) {
    progress = false;
    for (var url in __moduleMap) {
      var entry = __moduleMap[url];
      if (entry.scanned || entry.source == null) continue;
      entry.scanned = true;
      entry.specs = __moduleSpecifiers(entry.source);
      entry.deps = Object.create(null);
      for (var i = 0; i < entry.specs.length; i++) {
        var spec = entry.specs[i].spec;
        var abs = __moduleResolve(entry.base, spec);
        if (!abs) { entry.failed = true; entry.error = "cannot resolve " + spec; continue; }
        entry.deps[spec] = abs;
        if (!__moduleMap[abs]) { __moduleAdd(abs, abs, null, false, ""); progress = true; }
      }
    }
  }
  __modulePump();
  var busy = false, unseen = false, waiting = false;
  for (var u in __moduleMap) {
    var e = __moduleMap[u];
    if (e.fetching) busy = true;
    if (e.source != null && !e.scanned) unseen = true;
    if (e.source == null && !e.failed && !e.fetching) waiting = true;
  }
  if (busy || unseen) return;
  if (waiting) { __modulePump(); return; }
  __moduleFinalize();
}

function __moduleFinalize() {
  __moduleFinal = true;
  var n = 0;
  for (var url in __moduleMap) {
    var entry = __moduleMap[url];
    if (!entry.failed && entry.source != null) entry.key = "tbmod" + (n++);
  }
  for (var u in __moduleMap) {
    var item = __moduleMap[u];
    if (item.failed || item.source == null) continue;
    var keys = Object.create(null), bad = null;
    for (var spec in item.deps) {
      var dep = __moduleMap[item.deps[spec]];
      if (!dep || dep.failed || !dep.key) { bad = item.deps[spec]; break; }
      keys[spec] = dep.key;
    }
    if (bad) { item.failed = true; item.error = "dependency failed: " + bad; continue; }
    try {
      var rewritten = __moduleRewrite(item.source, item.specs, keys);
      item.module = parseModule(rewritten, item.url, "js");
      registerModule(item.key, item.module);
    } catch (error) {
      item.failed = true; item.key = ""; item.module = null;
      item.error = String(error && error.message ? error.message : error);
      __moduleReport(item.url, item.error);
    }
  }
  // A module parsed before a later module failed can already hold that
  // module's private key. Fail the dependents too, transitively, so linking
  // never tries to load a key that was not registered.
  var changed = true;
  while (changed) {
    changed = false;
    for (var u in __moduleMap) {
      var it = __moduleMap[u];
      if (it.failed || it.source == null) continue;
      for (var spec in it.deps) {
        var d = __moduleMap[it.deps[spec]];
        if (!d || d.failed || !d.key) {
          it.failed = true; it.module = null;
          it.error = "dependency failed: " + it.deps[spec];
          changed = true;
          break;
        }
      }
    }
  }
  __moduleRoot(0);
}

function __moduleReport(url, error) {
  console.error("module load failed: " + url + ": " + String(error && error.message ? error.message : error));
}

function __moduleRoot(index) {
  if (index >= __moduleRoots.length) { __moduleStartDocument(); return; }
  var root = __moduleRoots[index];
  var entry = __moduleMap[root.url];
  if (!entry) { __moduleReport(root.url, root.error || "not loaded"); __drain(); __moduleRoot(index + 1); return; }
  if (entry.failed || !entry.module) { __moduleReport(root.url, entry.error || root.error || "not available"); __drain(); __moduleRoot(index + 1); return; }
  try {
    moduleLink(entry.module);
    var evaluation = moduleEvaluate(entry.module);
    if (evaluation && typeof evaluation.then === "function") {
      evaluation.then(function() { __moduleRoot(index + 1); }, function(error) { __moduleReport(root.url, error); __moduleRoot(index + 1); });
      __drain();
    } else { __moduleRoot(index + 1); }
  } catch (error) { __moduleReport(root.url, error); __drain(); __moduleRoot(index + 1); }
}

function __moduleStartDocument() {
  __startupEvents();
  __emit("READY", "");
}

function __moduleBegin() {
  for (var i = 0; i < __moduleRoots.length; i++) {
    var root = __moduleRoots[i];
    __moduleAdd(root.url, root.base, root.source, root.failed, root.error);
  }
  __moduleAdvance();
}

function __start() {
  if (!__moduleRoots.length) { __startupEvents(); __emit("READY", ""); return; }
  __moduleBegin();
}

function __loop() {
  __start();
  while (true) {
    var line;
    if (__pendingLines.length) { line = __pendingLines.shift(); }
    else {
      try { line = readline(); } catch (error) { __error(error, "readline"); break; }
    }
    if (line === null) break;
    if (!__command(line)) break;
  }
  __emit("DONE", "");
}
function __unhex(hex) {
  var text = "";
  for (var i = 0; i + 1 < String(hex).length; i += 2) text += "%" + String(hex).substr(i, 2);
  try { return decodeURIComponent(text); } catch (error) { return ""; }
}
// Queries block the shell until their answer arrives, but fetch responses and
// ticks can arrive on the same pipe while a query is outstanding. Dropping those
// lines loses fetch bodies and stalls a module graph, so keep them for the main
// loop instead of discarding them.
var __pendingLines = [];
function __ask(kind, arg) {
  __emit("Q", kind, arg == null ? "" : String(arg));
  while (true) {
    var line = readline();
    if (line === null) return "";
    var trimmed = String(line).trim();
    var first = trimmed.charAt(0);
    // A fetch chunk is C|<request id>|<hex>. Canvas query replies also start
    // with C, but are C|<value> and have no second separator. Treating every C
    // line as a query reply made a chunk arriving during a module resolve look
    // like a failed resolve, which failed an otherwise healthy module graph.
    if (first === "C") {
      if (kind === "canvas" && trimmed.split("|").length === 2) return trimmed;
    } else if (first === "R" || first === "V" || first === "S" || first === "G" || first === "O" || first === "K" || first === "U") return trimmed;
    if (trimmed) __pendingLines.push(line);
  }
}
function __rectOf(node) {
  var parts = __ask("rect", node && node.id != null ? node.id : "").split("|");
  var x = Number(parts[2]) || 0, y = Number(parts[3]) || 0, w = Number(parts[4]) || 0, h = Number(parts[5]) || 0;
  return {x: x, y: y, left: x, top: y, width: w, height: h, right: x + w, bottom: y + h};
}
function __viewport() {
  var parts = __ask("viewport", "").split("|");
  return {scroll: Number(parts[1]) || 0, height: Number(parts[2]) || 0, width: Number(parts[3]) || 0, pageHeight: Number(parts[4]) || 0};
}
function __scrollTo(value) {
  var top = value;
  if (value && typeof value === "object") top = value.top;
  top = Number(top);
  if (!isFinite(top)) return;
  __ask("scroll", String(Math.round(top)));
}
function IntersectionObserver(callback, options) {
  this._callback = callback;
  this._options = options || {};
  this._targets = [];
  this._records = [];
  this.root = this._options.root || null;
  this.rootMargin = this._options.rootMargin || "0px";
  this.thresholds = this._options.threshold == null ? [0] : [].concat(this._options.threshold).map(Number);
  // The viewport is page state, not per-target state. One real query serves a
  // burst of observe() calls; later observations reuse it because scroll/resize
  // callbacks are not implemented yet.
  this._view = null;
}
IntersectionObserver.prototype._entry = function(target) {
  if (!target || !target.__raw) return null;
  var rect = __rectOf(target.__raw), view = this._view || (this._view = __viewport());
  var top = Math.max(rect.top, view.scroll);
  var bottom = Math.min(rect.bottom, view.scroll + view.height);
  var ratio = rect.height > 0 ? Math.max(0, bottom - top) / rect.height : 0;
  var threshold = this.thresholds.length ? this.thresholds[0] : 0;
  return {target: target, isIntersecting: ratio > 0 && ratio >= threshold, intersectionRatio: ratio,
          boundingClientRect: rect, intersectionRect: {top: top, bottom: bottom, left: rect.left, right: rect.right},
          rootBounds: {top: view.scroll, bottom: view.scroll + view.height}, time: Date.now()};
};
IntersectionObserver.prototype.observe = function(target) {
  if (!target || !target.__raw) return;
  for (var i = 0; i < this._targets.length; i++) if (this._targets[i] === target) return;
  this._targets.push(target);
  var entry = this._entry(target);
  if (entry && entry.isIntersecting) {
    var self = this;
    setTimeout(function() { if (self._targets.indexOf(target) >= 0) self._callback([entry], self); }, 0);
  }
};
IntersectionObserver.prototype.unobserve = function(target) {
  this._targets = this._targets.filter(function(t) { return t !== target; });
};
IntersectionObserver.prototype.disconnect = function() { this._targets = []; };
IntersectionObserver.prototype.takeRecords = function() { var out = this._records; this._records = []; return out; };
function __elementChild(node, last) {
  var kids = node.children.filter(function(c) { return c.tag !== "#text"; });
  return kids.length ? __wrap(kids[last ? kids.length - 1 : 0]) : null;
}
function __sibling(node, delta) {
  if (!node.parent) return null;
  var parent = __byId[node.parent];
  var kids = parent ? parent.children.filter(function(c) { return c.tag !== "#text"; }) : [];
  var at = kids.indexOf(node) + delta;
  return at >= 0 && at < kids.length ? __wrap(kids[at]) : null;
}
function __isAncestor(ancestor, node) {
  var at = node;
  while (at) { if (at === ancestor) return true; at = at.parent ? __byId[at.parent] : null; }
  return false;
}
function __dataset(node) {
  function propName(key) { return String(key).replace(/^data-/, "").replace(/-(.)/g, function(_, c) { return c.toUpperCase(); }); }
  var o = {};
  for (var key in node.attrs) if (key.indexOf("data-") === 0) {
    (function(k) { Object.defineProperty(o, propName(k), { get: function() { return node.attrs[k]; }, set: function(v) { node.attrs[k] = String(v); __emit("ATTR", node.id, __hex(k), __hex(v)); } }); })(key);
  }
  return o;
}
function __splitGroups(selector) {
  var out = [], start = 0, depth = 0, quote = "";
  selector = String(selector);
  for (var i = 0; i < selector.length; i++) {
    var ch = selector.charAt(i);
    if (quote) { if (ch === quote && selector.charAt(i - 1) !== "\\") quote = ""; continue; }
    if (ch === '"' || ch === "'") { quote = ch; continue; }
    if (ch === "[") depth++;
    else if (ch === "]") depth = Math.max(0, depth - 1);
    else if (ch === "," && depth === 0) { out.push(selector.slice(start, i)); start = i + 1; }
  }
  out.push(selector.slice(start));
  return out;
}
function __selectorTokens(selector) {
  var tokens = [], buf = "", comb = null, depth = 0, quote = "";
  function push() {
    if (buf.trim()) { tokens.push({comp: buf.trim(), comb: tokens.length ? (comb || " ") : " "}); buf = ""; comb = null; }
  }
  for (var i = 0; i < selector.length; i++) {
    var ch = selector.charAt(i);
    if (quote) { buf += ch; if (ch === quote && selector.charAt(i - 1) !== "\\") quote = ""; continue; }
    if (ch === '"' || ch === "'") { quote = ch; buf += ch; continue; }
    if (ch === "[") { depth++; buf += ch; continue; }
    if (ch === "]") { depth = Math.max(0, depth - 1); buf += ch; continue; }
    if (depth === 0 && /\s/.test(ch)) { push(); if (tokens.length && comb === null) comb = " "; continue; }
    if (depth === 0 && ch === ">") { push(); comb = ">"; continue; }
    buf += ch;
  }
  push();
  return tokens;
}
function __parseCompound(text) {
  var c = {tag: null, id: null, classes: [], attrs: [], pseudos: []};
  var i = 0;
  var m = text.match(/^([a-zA-Z][\w-]*|\*)/);
  if (m) { c.tag = m[1] === "*" ? null : m[1].toLowerCase(); i = m[1].length; }
  while (i < text.length) {
    var ch = text.charAt(i);
    if (ch === "#" || ch === ".") {
      var j = i + 1;
      while (j < text.length && /[\w-]/.test(text.charAt(j))) j++;
      var value = text.slice(i + 1, j);
      if (ch === "#") c.id = value; else c.classes.push(value);
      i = j;
    } else if (ch === "[") {
      var close = i + 1, q = "";
      for (; close < text.length; close++) {
        var cc = text.charAt(close);
        if (q) { if (cc === q) q = ""; continue; }
        if (cc === '"' || cc === "'") q = cc;
        else if (cc === "]") break;
      }
      var body = text.slice(i + 1, close);
      var am = body.match(/^\s*([^\s~|^$*=]+)\s*(?:(~=|\|=|\^=|\$=|\*=|=)\s*(.*?))?\s*$/);
      if (am) {
        var av = am[3] == null ? null : am[3].trim();
        if (av && (av.charAt(0) === '"' || av.charAt(0) === "'")) av = av.slice(1, -1);
        c.attrs.push({name: am[1], op: am[2] || null, value: av});
      }
      i = close + 1;
    } else if (ch === ":") {
      var k = i + 1;
      while (k < text.length && /[\w-]/.test(text.charAt(k))) k++;
      var name = text.slice(i + 1, k), arg = null;
      if (text.charAt(k) === "(") {
        var end = text.indexOf(")", k + 1);
        if (end < 0) end = text.length;
        arg = text.slice(k + 1, end); k = end + 1;
      }
      c.pseudos.push({name: name, arg: arg});
      i = k;
    } else { i++; }
  }
  return c;
}
function __nth(index, expr) {
  expr = String(expr || "").replace(/\s+/g, "").toLowerCase();
  if (expr === "odd") return index % 2 === 1;
  if (expr === "even") return index % 2 === 0;
  var m = expr.match(/^([+-]?\d*)n([+-]\d+)?$/);
  if (m) { var a = m[1] === "" || m[1] === "+" ? 1 : m[1] === "-" ? -1 : Number(m[1]); var b = Number(m[2] || 0); return a === 0 ? index === b : (index - b) / a >= 0 && (index - b) % a === 0; }
  var n = Number(expr);
  return isFinite(n) && index === n;
}
function __matchesCompound(node, comp) {
  if (!node || node.tag === "#text") return false;
  if (comp.tag && node.tag !== comp.tag) return false;
  if (comp.id != null && __attr(node, "id") !== comp.id) return false;
  var classes = (__attr(node, "class") || "").split(/\s+/).filter(Boolean);
  for (var i = 0; i < comp.classes.length; i++) if (classes.indexOf(comp.classes[i]) < 0) return false;
  for (i = 0; i < comp.attrs.length; i++) {
    var a = comp.attrs[i], value = __attr(node, a.name);
    if (value == null) return false;
    if (a.op === "=") { if (value !== a.value) return false; }
    else if (a.op === "^=") { if (!a.value || value.slice(0, a.value.length) !== a.value) return false; }
    else if (a.op === "$=") { if (!a.value || value.slice(-a.value.length) !== a.value) return false; }
    else if (a.op === "*=") { if (!a.value || value.indexOf(a.value) < 0) return false; }
    else if (a.op === "~=") { if (value.split(/\s+/).indexOf(a.value) < 0) return false; }
    else if (a.op === "|=") { if (value !== a.value && value.indexOf(a.value + "-") !== 0) return false; }
  }
  for (i = 0; i < comp.pseudos.length; i++) {
    var p = comp.pseudos[i], parent = node.parent ? __byId[node.parent] : null;
    var siblings = parent ? parent.children.filter(function(c) { return c.tag !== "#text"; }) : [node];
    var at = siblings.indexOf(node) + 1;
    if (p.name === "first-child") { if (at !== 1) return false; }
    else if (p.name === "last-child") { if (at !== siblings.length) return false; }
    else if (p.name === "only-child") { if (siblings.length !== 1) return false; }
    else if (p.name === "empty") { if (node.children.length) return false; }
    else if (p.name === "nth-child") { if (!__nth(at, p.arg)) return false; }
    else if (p.name === "first-of-type" || p.name === "last-of-type" || p.name === "nth-of-type") {
      var same = siblings.filter(function(c) { return c.tag === node.tag; }), typeAt = same.indexOf(node) + 1;
      if (p.name === "first-of-type" && typeAt !== 1) return false;
      if (p.name === "last-of-type" && typeAt !== same.length) return false;
      if (p.name === "nth-of-type" && !__nth(typeAt, p.arg)) return false;
    } else if (p.name === "not") { if (p.arg && __matchesSelector(node, p.arg)) return false; }
    else return false;
  }
  return true;
}
function __matchesAt(node, tokens, at) {
  if (!__matchesCompound(node, __parseCompound(tokens[at].comp))) return false;
  if (at === 0) return true;
  var parent = node.parent ? __byId[node.parent] : null;
  if (tokens[at].comb === ">") return __matchesAt(parent, tokens, at - 1);
  for (; parent; parent = parent.parent ? __byId[parent.parent] : null) if (__matchesAt(parent, tokens, at - 1)) return true;
  return false;
}
function __matchesSelector(node, selector) {
  if (!node || node.tag === "#text") return false;
  var groups = null;
  try { groups = __splitGroups(String(selector)); } catch (error) { return false; }
  for (var i = 0; i < groups.length; i++) {
    var tokens = __selectorTokens(groups[i]);
    if (!tokens.length) continue;
    try { if (__matchesAt(node, tokens, tokens.length - 1)) return true; } catch (error) { return false; }
  }
  return false;
}
function __queryAll(root, selector, first) {
  var out = [], seen = Object.create(null), groups = [];
  try { groups = __splitGroups(String(selector)); } catch (error) { groups = []; }
  var parsed = [];
  for (var g = 0; g < groups.length; g++) { var tokens = __selectorTokens(groups[g]); if (tokens.length) parsed.push(tokens); }
  function walk(node) {
    var kids = node.children || [];
    for (var i = 0; i < kids.length; i++) {
      var child = kids[i];
      if (child.tag !== "#text") {
        for (var j = 0; j < parsed.length; j++) {
          try { if (__matchesAt(child, parsed[j], parsed[j].length - 1)) { if (!seen[child.id]) { seen[child.id] = true; out.push(__wrap(child)); } break; } } catch (error) {}
        }
      }
      if ((!first || !out.length) && child.children.length) walk(child);
    }
  }
  walk(root || __byId["0"]);
  if (first) return out.length ? out[0] : null;
  out.item = function(i) { return this[Number(i) | 0] || null; };
  return out;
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
  getElementsByClassName: function(name) {
    var names = String(name).split(/\s+/).filter(Boolean), out = [];
    for (var key in __byId) { var n = __byId[key], classes = (__attr(n, "class") || "").split(/\s+/); if (n.tag !== "#text" && names.every(function(x) { return classes.indexOf(x) >= 0; })) out.push(__wrap(n)); }
    out.item = function(i) { return this[Number(i) | 0] || null; };
    return out;
  },
  getElementsByTagName: function(tag) {
    var wanted = String(tag).toLowerCase(), out = [];
    for (var key in __byId) { var n = __byId[key]; if (n.tag !== "#text" && (wanted === "*" || n.tag === wanted)) out.push(__wrap(n)); }
    out.item = function(i) { return this[Number(i) | 0] || null; };
    return out;
  },
  querySelector: function(sel) { return __queryAll(__byId["0"], sel, true); },
  querySelectorAll: function(sel) { return __queryAll(__byId["0"], sel, false); },
  createElement: function(tag) { var n = __make("n" + (__next++), null, String(tag).toLowerCase(), {}, ""); __emit("CREATE", n.id, n.tag, __hex("")); return __wrap(n); },
  createTextNode: function(text) { var n = __make("n" + (__next++), null, "#text", {}, String(text)); __emit("CREATE", n.id, "#text", __hex(text)); return __wrap(n); },
  addEventListener: function(t, f, o) { __listen("0", String(t), f, o); },
  removeEventListener: function(t, f, o) { __unlisten("0", String(t), f, o); },
  dispatchEvent: function(e) { return __dispatchTo("0", e); },
  createEvent: function() { return __event("Event", {}); }
};
function Event(type, init) { return __event(type, init); }
function MouseEvent(type, init) {
  var e = __event(type, init || {});
  if (init) { e.clientX = Number(init.clientX) || 0; e.clientY = Number(init.clientY) || 0; e.button = Number(init.button) || 0; }
  return e;
}
function KeyboardEvent(type, init) { var e = __event(type, init || {}); if (init) e.key = init.key || ""; return e; }
var console = {
  log: function() { var a = []; for (var i = 0; i < arguments.length; i++) a.push(String(arguments[i])); __emit("LOG", __hex(a.join(" "))); },
  error: function() { var a = []; for (var i = 0; i < arguments.length; i++) a.push(String(arguments[i])); __emit("ERR", __hex(a.join(" "))); }
};
// ---------------------------------------------------- asynchronous web APIs
// These run inside the same SpiderMonkey shell as the document driver. Network
// work is performed by the browser process over its own TLS/TCP stack; the
// guest only receives protocol events, so no host or Linux dependency is
// involved. Every asynchronous event below drains the native job queue so a
// resolved promise runs before the next macrotask.
var __fetches = Object.create(null);
var __fetchNext = 1;
function __hexBytes(bytes) {
  var s = "";
  for (var i = 0; i < bytes.length; i++) {
    var h = Number(bytes[i]).toString(16);
    s += h.length < 2 ? "0" + h : h;
  }
  return s;
}
function __unhexBytes(hex) {
  var out = [];
  var text = String(hex || "");
  for (var i = 0; i + 1 < text.length; i += 2) {
    var byte = parseInt(text.substr(i, 2), 16);
    if (!isFinite(byte)) break;
    out.push(byte);
  }
  return new Uint8Array(out);
}
function __utf8(bytes) {
  var out = "", i = 0;
  while (i < bytes.length) {
    var b = bytes[i++];
    if (b < 0x80) { out += String.fromCharCode(b); continue; }
    if (b >= 0xC2 && b < 0xE0 && i < bytes.length) {
      out += String.fromCharCode(((b & 0x1F) << 6) | (bytes[i++] & 0x3F));
      continue;
    }
    if (b >= 0xE0 && b < 0xF0 && i + 1 < bytes.length) {
      out += String.fromCharCode(((b & 0x0F) << 12) | ((bytes[i] & 0x3F) << 6) | (bytes[i + 1] & 0x3F));
      i += 2;
      continue;
    }
    if (b >= 0xF0 && b < 0xF5 && i + 2 < bytes.length) {
      var cp = ((b & 0x07) << 18) | ((bytes[i] & 0x3F) << 12) | ((bytes[i + 1] & 0x3F) << 6) | (bytes[i + 2] & 0x3F);
      i += 3;
      cp -= 0x10000;
      out += String.fromCharCode(0xD800 + (cp >> 10), 0xDC00 + (cp & 0x3FF));
      continue;
    }
    out += "\uFFFD";
  }
  return out;
}
function __concat(chunks) {
  var total = 0;
  for (var i = 0; i < chunks.length; i++) total += chunks[i].length;
  var out = new Uint8Array(total), at = 0;
  for (var i = 0; i < chunks.length; i++) { out.set(chunks[i], at); at += chunks[i].length; }
  return out;
}
function __abortError() {
  var error = new Error("The operation was aborted.");
  error.name = "AbortError";
  return error;
}
function AbortController() {
  var self = this;
  var listeners = [];
  self.signal = {
    aborted: false,
    reason: undefined,
    onabort: null,
    addEventListener: function(type, fn) { if (type === "abort" && typeof fn === "function") listeners.push(fn); },
    removeEventListener: function(type, fn) { listeners = listeners.filter(function(have) { return have !== fn; }); }
  };
  self.abort = function(reason) {
    if (self.signal.aborted) return;
    self.signal.aborted = true;
    self.signal.reason = reason === undefined ? __abortError() : reason;
    if (typeof self.signal.onabort === "function") { try { self.signal.onabort.call(self.signal, {type: "abort", target: self.signal}); } catch (e) { __error(e, "abort"); } }
    for (var i = 0; i < listeners.length; i++) { try { listeners[i].call(self.signal, {type: "abort", target: self.signal}); } catch (e) { __error(e, "abort"); } }
  };
}
function __headerMap(text) {
  var map = [];
  var lines = text ? String(text).split("\n") : [];
  for (var i = 0; i < lines.length; i++) {
    var at = lines[i].indexOf(":");
    if (at <= 0) continue;
    map.push([lines[i].slice(0, at).trim().toLowerCase(), lines[i].slice(at + 1).trim()]);
  }
  return {
    get: function(name) {
      var key = String(name).toLowerCase(), values = [];
      for (var i = 0; i < map.length; i++) if (map[i][0] === key) values.push(map[i][1]);
      return values.length ? values.join(", ") : null;
    },
    has: function(name) { return this.get(name) !== null; },
    forEach: function(fn, thisArg) { for (var i = 0; i < map.length; i++) fn.call(thisArg, map[i][1], map[i][0], this); },
    entries: function() { return map.slice(); }
  };
}
function __statusText(status) {
  var names = {200: "OK", 201: "Created", 202: "Accepted", 204: "No Content", 301: "Moved Permanently", 302: "Found", 303: "See Other", 304: "Not Modified", 307: "Temporary Redirect", 308: "Permanent Redirect", 400: "Bad Request", 401: "Unauthorized", 403: "Forbidden", 404: "Not Found", 500: "Internal Server Error"};
  return names[status] || "";
}
function __makeResponse(entry) {
  var queue = [];
  var waiters = [];
  var reader = {
    read: function() {
      if (entry.error) return Promise.reject(entry.error);
      if (queue.length) return Promise.resolve({value: queue.shift(), done: false});
      if (entry.ended) return Promise.resolve({value: undefined, done: true});
      return new Promise(function(resolve, reject) { waiters.push({resolve: resolve, reject: reject}); });
    },
    cancel: function() {
      entry.aborted = true;
      __emit("AB", entry.id);
      return Promise.resolve();
    },
    releaseLock: function() {}
  };
  function waitBody() {
    if (entry.error) return Promise.reject(entry.error);
    if (entry.ended) return Promise.resolve();
    return new Promise(function(resolve, reject) { entry.bodyWaiters.push({resolve: resolve, reject: reject}); });
  }
  function allBytes() { return __concat(entry.chunks); }
  var response = {
    status: entry.status,
    statusText: __statusText(entry.status),
    ok: entry.status >= 200 && entry.status < 300,
    url: entry.url || "",
    redirected: !!entry.redirected,
    headers: __headerMap(entry.headerText),
    body: { getReader: function() { return reader; } },
    text: function() { return waitBody().then(function() { return __utf8(allBytes()); }); },
    json: function() { return response.text().then(function(text) { return JSON.parse(text); }); },
    arrayBuffer: function() {
      return waitBody().then(function() {
        var bytes = allBytes(), buffer = new ArrayBuffer(bytes.length);
        new Uint8Array(buffer).set(bytes);
        return buffer;
      });
    }
  };
  entry.queue = queue;
  entry.waiters = waiters;
  entry.chunks = [];
  entry.bodyWaiters = [];
  return response;
}
function __fetchHeaders(init) {
  var lines = [];
  if (init && typeof init === "object") {
    if (typeof init.forEach === "function" && typeof init.get === "function") {
      init.forEach(function(value, key) { lines.push(key + ": " + value); });
    } else {
      for (var key in init) if (Object.prototype.hasOwnProperty.call(init, key)) lines.push(key + ": " + init[key]);
    }
  }
  return lines.join("\n");
}
function fetch(input, init) {
  init = init || {};
  var method = String(init.method || "GET").toUpperCase();
  var url = String(input == null ? "" : input);
  var credentials = (init.credentials === "omit" || init.credentials === "include") ? init.credentials : "same-origin";
  var signal = init.signal;
  var id = String(__fetchNext++);
  var entry = {id: id, kind: "f", status: 0, headerText: "", url: url, redirected: false, error: null, ended: false, aborted: false, settled: false, queue: [], chunks: [], waiters: [], bodyWaiters: []};
  var promise = new Promise(function(resolve, reject) { entry.resolve = resolve; entry.reject = reject; });
  function abort() {
    entry.aborted = true;
    __emit("AB", id);
    __failFetch(entry, (signal && signal.reason) || __abortError());
  }
  if (signal && signal.aborted) {
    entry.error = __abortError();
    entry.reject(entry.error);
    return promise;
  }
  if (signal && typeof signal.addEventListener === "function") signal.addEventListener("abort", abort);
  __fetches[id] = entry;
  var body = init.body == null ? "" : (typeof init.body === "string" ? init.body : __hexBytes(new Uint8Array(init.body)));
  __emit("FETCH", id, "f", __hex(method), __hex(url), __hex(__fetchHeaders(init.headers)), typeof init.body === "string" ? __hex(body) : body, credentials);
  return promise;
}
function __failFetch(entry, error) {
  if (!entry) return;
  entry.error = error;
  entry.ended = true;
  if (!entry.settled) { entry.settled = true; try { entry.reject(error); } catch (e) {} }
  while (entry.waiters.length) { var waiter = entry.waiters.shift(); try { waiter.reject(error); } catch (e) {} }
  while (entry.bodyWaiters.length) { var body = entry.bodyWaiters.shift(); try { body.reject(error); } catch (e) {} }
  if (entry.kind === "x") __xhrError(entry, error);
}
function __fetchHead(id, status, headerText, url, redirected) {
  var entry = __fetches[String(id)];
  if (!entry || entry.error) return;
  entry.status = status; entry.headerText = headerText; entry.url = url; entry.redirected = redirected;
  if (entry.kind === "x") { __xhrHead(entry); return; }
  var response = __makeResponse(entry);
  entry.response = response;
  entry.settled = true;
  try { entry.resolve(response); } catch (e) { __error(e, "fetch resolve"); }
}
function __fetchChunk(id, bytes) {
  var entry = __fetches[String(id)];
  if (!entry || entry.error || entry.ended) return;
  if (entry.kind === "x") { __xhrChunk(entry, bytes); return; }
  entry.chunks.push(bytes);
  entry.queue.push(bytes);
  // A present read is satisfied from the queue, not with a copy of the chunk,
  // so a chunk can never be observed twice (once by a waiter, once by the
  // next read of the queue).
  while (entry.waiters.length && entry.queue.length) {
    var waiter = entry.waiters.shift();
    try { waiter.resolve({value: entry.queue.shift(), done: false}); } catch (e) {}
  }
}
function __fetchEnd(id) {
  var entry = __fetches[String(id)];
  if (!entry || entry.error) return;
  entry.ended = true;
  while (entry.waiters.length) { var waiter = entry.waiters.shift(); try { waiter.resolve({value: undefined, done: true}); } catch (e) {} }
  while (entry.bodyWaiters.length) { var body = entry.bodyWaiters.shift(); try { body.resolve(); } catch (e) {} }
  if (entry.kind === "x") __xhrEnd(entry);
  delete __fetches[String(id)];
}
function __fetchError(id, message) {
  var entry = __fetches[String(id)];
  if (!entry) return;
  __failFetch(entry, new TypeError(String(message || "network error")));
  delete __fetches[String(id)];
}
// A minimal async XHR: readyState 0..4, status, responseText, progress/load/error.
function XMLHttpRequest() {
  var self = this;
  self.readyState = 0; self.status = 0; self.statusText = ""; self.responseText = ""; self.response = "";
  self.responseType = ""; self.onload = null; self.onerror = null; self.onprogress = null; self.onreadystatechange = null;
  self.withCredentials = false;
  self.__headers = []; self.__listeners = Object.create(null); self.__entry = null;
  self.open = function(method, url) { self.__method = String(method || "GET").toUpperCase(); self.__url = String(url); self.readyState = 1; __xhrFire(self, "readystatechange"); };
  self.setRequestHeader = function(name, value) { self.__headers.push([String(name), String(value)]); };
  self.send = function(body) {
    var id = String(__fetchNext++);
    var lines = [];
    for (var i = 0; i < self.__headers.length; i++) lines.push(self.__headers[i][0] + ": " + self.__headers[i][1]);
    var entry = {id: id, kind: "x", xhr: self, status: 0, headerText: "", url: self.__url, redirected: false, error: null, ended: false, settled: true, reject: function() {}, chunks: [], queue: [], waiters: [], bodyWaiters: [], total: 0, loaded: 0};
    self.__entry = entry;
    __fetches[id] = entry;
    var payload = body == null ? "" : (typeof body === "string" ? __hex(body) : __hexBytes(new Uint8Array(body)));
    __emit("FETCH", id, "x", __hex(self.__method), __hex(self.__url), __hex(lines.join("\n")), payload, self.withCredentials ? "include" : "same-origin");
  };
  self.abort = function() {
    if (self.__entry) { __emit("AB", self.__entry.id); __xhrError(self.__entry, __abortError()); }
  };
  self.getAllResponseHeaders = function() { return self.__entry ? self.__entry.headerText : ""; };
  self.addEventListener = function(type, fn) { if (typeof fn === "function") (self.__listeners[type] || (self.__listeners[type] = [])).push(fn); };
  self.removeEventListener = function(type, fn) { if (self.__listeners[type]) self.__listeners[type] = self.__listeners[type].filter(function(have) { return have !== fn; }); };
}
function __xhrFire(xhr, type, extra) {
  var event = {type: type, target: xhr, currentTarget: xhr};
  if (extra) for (var key in extra) event[key] = extra[key];
  var handler = xhr["on" + type];
  if (typeof handler === "function") { try { handler.call(xhr, event); } catch (e) { __error(e, "xhr " + type); } }
  var list = xhr.__listeners[type] || [];
  for (var i = 0; i < list.length; i++) { try { list[i].call(xhr, event); } catch (e) { __error(e, "xhr " + type); } }
}
function __xhrHead(entry) {
  var xhr = entry.xhr;
  xhr.status = entry.status;
  xhr.statusText = __statusText(entry.status);
  var length = __headerMap(entry.headerText).get("content-length");
  entry.total = length === null ? 0 : Number(length) || 0;
  xhr.readyState = 2;
  __xhrFire(xhr, "readystatechange");
}
function __xhrChunk(entry, bytes) {
  var xhr = entry.xhr;
  entry.chunks.push(bytes);
  entry.loaded += bytes.length;
  xhr.responseText = __utf8(__concat(entry.chunks));
  xhr.response = xhr.responseText;
  xhr.readyState = 3;
  __xhrFire(xhr, "readystatechange");
  __xhrFire(xhr, "progress", {lengthComputable: entry.total > 0, loaded: entry.loaded, total: entry.total});
}
function __xhrEnd(entry) {
  var xhr = entry.xhr;
  xhr.readyState = 4;
  xhr.responseText = __utf8(__concat(entry.chunks));
  if (xhr.responseType === "json") { try { xhr.response = JSON.parse(xhr.responseText); } catch (e) { xhr.response = null; } }
  else if (xhr.responseType === "arraybuffer") { var bytes = __concat(entry.chunks), buffer = new ArrayBuffer(bytes.length); new Uint8Array(buffer).set(bytes); xhr.response = buffer; }
  else xhr.response = xhr.responseText;
  __xhrFire(xhr, "readystatechange");
  __xhrFire(xhr, "load");
  __xhrFire(xhr, "loadend");
}
function __xhrError(entry, error) {
  var xhr = entry.xhr;
  if (xhr.readyState === 4) return;
  xhr.readyState = 4; xhr.status = 0; xhr.responseText = "";
  __xhrFire(xhr, "readystatechange");
  __xhrFire(xhr, "error", {error: error});
  __xhrFire(xhr, "loadend");
}
// localStorage/sessionStorage are host-backed: the browser owns the quota and
// persistence, the shell only exposes the synchronous Web Storage surface.
function __storageRequest(kind, op, key, value) {
  var reply = __ask("storage", kind + "|" + op + "|" + __hex(key == null ? "" : key) + "|" + __hex(value == null ? "" : value));
  if (reply.charAt(0) === "G") {
    var parts = reply.slice(2).split("|");
    return parts[0] === "1" ? __unhex(parts[1] || "") : null;
  }
  if (reply.charAt(0) === "O") {
    var rest = reply.slice(2);
    if (rest.indexOf("err") === 0) { var error = new Error(rest.slice(4) || "storage error"); error.name = "QuotaExceededError"; throw error; }
    return rest;
  }
  return null;
}
function __storageArea(kind) {
  return {
    getItem: function(key) { return __storageRequest(kind, "get", String(key)); },
    setItem: function(key, value) { __storageRequest(kind, "set", String(key), String(value)); },
    removeItem: function(key) { __storageRequest(kind, "remove", String(key)); },
    clear: function() { __storageRequest(kind, "clear"); },
    key: function(index) { return __storageRequest(kind, "key", String(Number(index) | 0)); },
    get length() { return Number(__storageRequest(kind, "length")) || 0; }
  };
}
// ------------------------------------------------------------- WebSocket
// The browser owns the TCP/TLS connection and the framing. The shell keeps one
// socket object per id and receives W|<id>|open|message|close|error lines on
// the same pipe as every other asynchronous event, so a script never needs a
// host socket, a thread or a shared buffer.
var __wsById = Object.create(null);
var __wsNext = 1;
function WebSocket(url, protocols) {
  if (!(this instanceof WebSocket)) throw new TypeError("WebSocket must be constructed with new");
  var list = [];
  if (typeof protocols === "string") list = [protocols];
  else if (protocols && typeof protocols.length === "number") {
    for (var i = 0; i < protocols.length; i++) list.push(String(protocols[i]));
  }
  var self = this;
  self.__id = String(__wsNext++);
  self.__listeners = Object.create(null);
  self.url = String(url);
  self.readyState = WebSocket.CONNECTING;
  self.bufferedAmount = 0;
  self.binaryType = "blob";
  self.extensions = "";
  self.protocol = "";
  self.onopen = null;
  self.onmessage = null;
  self.onerror = null;
  self.onclose = null;
  __wsById[self.__id] = self;
  __emit("WS", self.__id, __hex(self.url), __hex(list.join(",")));
}
WebSocket.CONNECTING = 0;
WebSocket.OPEN = 1;
WebSocket.CLOSING = 2;
WebSocket.CLOSED = 3;
WebSocket.prototype.addEventListener = function(type, fn) {
  if (typeof fn === "function") (this.__listeners[String(type)] || (this.__listeners[String(type)] = [])).push(fn);
};
WebSocket.prototype.removeEventListener = function(type, fn) {
  var list = this.__listeners[String(type)];
  if (list) this.__listeners[String(type)] = list.filter(function(have) { return have !== fn; });
};
WebSocket.prototype.dispatchEvent = function(event) {
  if (!event || typeof event.type !== "string") return false;
  __wsFire(this, event.type, event);
  return true;
};
WebSocket.prototype.send = function(data) {
  if (this.readyState !== WebSocket.OPEN) throw new Error("WebSocket is not open");
  var binary = false, bytes = "";
  if (typeof ArrayBuffer !== "undefined" && data instanceof ArrayBuffer) {
    binary = true; bytes = __hexBytes(new Uint8Array(data));
  } else if (typeof ArrayBuffer !== "undefined" && ArrayBuffer.isView && ArrayBuffer.isView(data)) {
    binary = true;
    bytes = __hexBytes(new Uint8Array(data.buffer, data.byteOffset || 0, data.byteLength));
  } else {
    bytes = __hex(String(data));
  }
  __emit("WSS", this.__id, binary ? "1" : "0", bytes);
};
WebSocket.prototype.close = function(code, reason) {
  if (this.readyState === WebSocket.CLOSING || this.readyState === WebSocket.CLOSED) return;
  var status = code == null ? 1000 : Number(code) | 0;
  if (status !== 1000 && (status < 3000 || status > 4999)) status = 1000;
  __emit("WSX", this.__id, status, __hex(reason == null ? "" : String(reason)));
  this.readyState = WebSocket.CLOSING;
};
function __wsFire(socket, type, event) {
  if (!socket) return;
  if (!event) event = {type: type, target: socket, currentTarget: socket};
  event.type = type;
  event.target = socket;
  event.currentTarget = socket;
  var handler = socket["on" + type];
  if (typeof handler === "function") { try { handler.call(socket, event); } catch (error) { __error(error, "ws " + type); } }
  var list = socket.__listeners[type] || [];
  for (var i = 0; i < list.length; i++) { try { list[i].call(socket, event); } catch (error) { __error(error, "ws " + type); } }
}
function __wsEvent(id, kind, a, b) {
  var socket = __wsById[String(id)];
  if (!socket) return;
  if (kind === "open") {
    socket.readyState = WebSocket.OPEN;
    socket.protocol = a ? __unhex(a) : "";
    __wsFire(socket, "open");
  } else if (kind === "m") {
    var binary = a === "1";
    var data;
    if (binary) {
      var bytes = __unhexBytes(b || "");
      if (socket.binaryType === "arraybuffer") {
        var buffer = new ArrayBuffer(bytes.length);
        new Uint8Array(buffer).set(bytes);
        data = buffer;
      } else { data = bytes; }
    } else { data = __unhex(b || ""); }
    __wsFire(socket, "message", {data: data, origin: ""});
  } else if (kind === "close") {
    socket.readyState = WebSocket.CLOSED;
    __wsFire(socket, "close", {code: Number(a) || 1006, reason: __unhex(b || ""), wasClean: Number(a) === 1000});
    delete __wsById[String(id)];
  } else if (kind === "e") {
    socket.readyState = WebSocket.CLOSED;
    __wsFire(socket, "error", {message: __unhex(a || "")});
    __wsFire(socket, "close", {code: 1006, reason: "", wasClean: false});
    delete __wsById[String(id)];
  }
}
var localStorage = __storageArea("local");
var sessionStorage = __storageArea("session");
Object.defineProperty(document, "cookie", {
  configurable: true,
  get: function() { var reply = __ask("cookie", ""); return reply.charAt(0) === "K" ? __unhex(reply.slice(2)) : ""; },
  set: function(value) {
    var reply = __ask("cookie", "set|" + __hex(String(value)));
    if (reply.charAt(0) === "O" && reply.slice(2).indexOf("err") === 0) throw new Error("the cookie was rejected");
  }
});
// requestAnimationFrame is driven by the browser's present path: the host sends
// one F command for each presented frame while a callback is pending.
var __raf = [];
var __rafNext = 1;
var __rafPending = false;
function requestAnimationFrame(fn) {
  if (typeof fn !== "function") return 0;
  var id = __rafNext++;
  __raf.push({id: id, fn: fn, cancelled: false});
  if (!__rafPending) { __rafPending = true; __emit("RAF", 1); }
  return id;
}
function cancelAnimationFrame(id) {
  for (var i = 0; i < __raf.length; i++) if (__raf[i].id === Number(id)) __raf[i].cancelled = true;
  __raf = __raf.filter(function(entry) { return !entry.cancelled; });
  if (!__raf.length && __rafPending) { __rafPending = false; __emit("RAF", 0); }
}
function __frame(timestamp) {
  var ts = Number(timestamp) || 0;
  if (ts > __clock) __clock = ts;
  var due = __raf;
  __raf = [];
  for (var i = 0; i < due.length; i++) {
    if (due[i].cancelled) continue;
    try { due[i].fn(ts); } catch (error) { __error(error, "rAF"); }
  }
  __drain();
  if (!__raf.length && __rafPending) { __rafPending = false; __emit("RAF", 0); }
}
var performance = { now: function() { return __clock; } };
var window = this;
window.document = document;
window.fetch = fetch;
window.AbortController = AbortController;
window.WebSocket = WebSocket;
window.XMLHttpRequest = XMLHttpRequest;
window.localStorage = localStorage;
window.sessionStorage = sessionStorage;
window.requestAnimationFrame = requestAnimationFrame;
window.cancelAnimationFrame = cancelAnimationFrame;
window.performance = performance;
window.console = console;
window.addEventListener = document.addEventListener;
window.removeEventListener = document.removeEventListener;
window.dispatchEvent = document.dispatchEvent;
window.setTimeout = setTimeout;
window.setInterval = setInterval;
window.clearTimeout = clearTimeout;
window.clearInterval = clearInterval;
window.queueMicrotask = queueMicrotask;
window.IntersectionObserver = IntersectionObserver;
window.scrollTo = __scrollTo;
Object.defineProperty(window, "scrollY", {get: function() { return __viewport().scroll; }, configurable: true});
Object.defineProperty(window, "scrollX", {get: function() { return 0; }, configurable: true});
Object.defineProperty(window, "innerWidth", {get: function() { return __viewport().width; }, configurable: true});
Object.defineProperty(window, "innerHeight", {get: function() { return __viewport().height; }, configurable: true});
window.Event = Event;
window.MouseEvent = MouseEvent;
window.KeyboardEvent = KeyboardEvent;
function __error(e, where) {
  var message = e && e.message ? e.message : String(e);
  if (where) message += " [" + where + "]";
  __emit("ERR", __hex(message));
}
"##,
    );
    // The software WebGL implementation must run before any page script: a
    // page calls getContext("webgl") synchronously, and its `var __GL` table
    // is initialised by this text. Function declarations are hoisted, but a
    // var initialiser that comes later is not defined yet.
    out.push_str(include_str!("webgl.js"));
    out.push('\n');
    // Classic scripts run in page order. Deferred scripts follow the ordinary
    // batch, and async scripts follow those. The helper is launched only after
    // the browser has fetched every external script, so this is deliberately
    // not a claim that async runs at fetch completion time.
    let mut order: Vec<(usize, &Script)> = scripts.iter().enumerate().filter(|(_, s)| !s.module && !s.defer && !s.asynchronous).collect();
    order.extend(scripts.iter().enumerate().filter(|(_, s)| !s.module && s.defer && !s.asynchronous));
    order.extend(scripts.iter().enumerate().filter(|(_, s)| !s.module && s.asynchronous));
    for (ordinal, script) in order {
        let Some(source) = script.ready() else { continue };
        if out.len().saturating_add(source.len()) > MAX_DRIVER_BYTES {
            return Err(String::from("page scripts exceed the document driver limit"));
        }
        let label = script.key.clone();
        let label = if label.is_empty() { format!("inline#{}", ordinal + 1) } else { label };
        out.push_str("\ntry {\n");
        out.push_str(source);
        out.push_str("\n} catch (__e) { __error(__e, ");
        js_string(&label, &mut out);
        out.push_str("); }\n__drain();\n");
    }
    // Module scripts are not run as classic code. Their bodies and resolved
    // base URLs are handed to the driver's module loader, which fetches the
    // rest of the graph over the browser's network stack and links it with
    // SpiderMonkey's native module API after the classic scripts have run.
    out.push('\n');
    out.push_str("\n__moduleRoots = [\n");
    for (ordinal, script) in scripts.iter().enumerate().filter(|(_, s)| s.module) {
        let base_url = script.src.as_ref().map(|url| url.without_fragment()).unwrap_or_else(|| base.to_string());
        let url = if script.src.is_some() { base_url.clone() } else { format!("{base}#inline-module-{}", ordinal + 1) };
        out.push_str("  {url:");
        js_string(&url, &mut out);
        out.push_str(",base:");
        js_string(&base_url, &mut out);
        out.push_str(",source:");
        match script.ready() {
            Some(source) => js_string(source, &mut out),
            None => out.push_str("null"),
        }
        out.push_str(",failed:");
        out.push_str(if script.failed { "true" } else { "false" });
        out.push_str(",error:");
        js_string(if script.failed { "the browser could not fetch this module" } else { "" }, &mut out);
        out.push_str("},\n");
    }
    out.push_str("];\n__loop();\n})();\n");
    if out.len() > MAX_DRIVER_BYTES {
        return Err(String::from("page scripts exceed the document driver limit"));
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Log(String),
    Error(String),
    Create {
        id: String,
        tag: String,
        text: String,
    },
    Append {
        parent: String,
        child: String,
    },
    Insert {
        parent: String,
        reference: String,
        child: String,
    },
    Text {
        id: String,
        text: String,
    },
    Attr {
        id: String,
        name: String,
        value: String,
    },
    Style {
        id: String,
        name: String,
        value: String,
    },
    Class {
        id: String,
        action: String,
        name: String,
    },
    Remove {
        id: String,
    },
    /// The startup scripts and load events finished; the shell is now waiting
    /// for browser-dispatched input and timer ticks.
    Ready,
    /// Relative monotonic deadline for the next timer, or `None` when idle.
    Wake(Option<u64>),
    /// A synchronous layout query from a page script. The browser answers on
    /// the helper's stdin while the helper is blocked in `readline`.
    QueryRect(String),
    QueryViewport,
    QueryScroll(i32),
    /// Web Storage is host-owned so quotas and persistence are real, not
    /// per-shell state that disappears with the document.
    QueryStorage {
        kind: String,
        op: String,
        key: String,
        value: String,
    },
    QueryCookie,
    SetCookie(String),
    /// Resolves a module specifier against the importing module's URL. The
    /// browser owns URL parsing so the driver does not duplicate it.
    QueryResolve {
        base: String,
        spec: String,
    },
    /// One canvas 2D context call. `args` are protocol strings; text is hex.
    Canvas {
        id: String,
        command: String,
        args: Vec<String>,
    },
    /// A synchronous canvas query (measurement, pixel rows, PNG bytes).
    QueryCanvas {
        id: String,
        command: String,
        args: Vec<String>,
    },
    /// Starts a page WebSocket. The browser resolves and opens it; the shell
    /// gets `W|` events on the same pipe as fetch responses.
    Ws {
        id: String,
        url: String,
        protocols: String,
    },
    /// Sends one text (`binary == false`) or binary message.
    WsSend {
        id: String,
        binary: bool,
        data: Vec<u8>,
    },
    /// Starts the closing handshake with a status code and reason.
    WsClose {
        id: String,
        code: u16,
        reason: String,
    },
    /// One `HTMLMediaElement` method or property change. The value is a
    /// protocol string: milliseconds for time, percent for volume, `1`/`0`
    /// for mute and loop.
    Media {
        id: String,
        command: String,
        value: String,
    },
    /// A script-originated fetch/XHR. `kind` is `f` or `x`, and `credentials`
    /// is the normalized Fetch `RequestCredentials` mode.
    Fetch {
        id: String,
        kind: String,
        method: String,
        url: String,
        headers: String,
        body: Vec<u8>,
        credentials: String,
    },
    Abort(String),
    /// Toggles whether the browser must keep presenting frames for rAF.
    Raf(bool),
    Done,
}

fn unhex_bytes(value: &str) -> Vec<u8> {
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
    out
}

fn unhex(value: &str) -> String {
    String::from_utf8_lossy(&unhex_bytes(value)).into_owned()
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
        "READY" => Op::Ready,
        "WAKE" => Op::Wake(parts.next().and_then(|value| value.parse().ok())),
        "FETCH" => Op::Fetch {
            id: arg(&mut parts),
            kind: arg(&mut parts),
            method: unhex(parts.next().unwrap_or("")),
            url: unhex(parts.next().unwrap_or("")),
            headers: unhex(parts.next().unwrap_or("")),
            body: unhex_bytes(parts.next().unwrap_or("")),
            credentials: arg(&mut parts),
        },
        "AB" => Op::Abort(arg(&mut parts)),
        "WS" => Op::Ws {
            id: arg(&mut parts),
            url: unhex(parts.next().unwrap_or("")),
            protocols: unhex(parts.next().unwrap_or("")),
        },
        "WSS" => Op::WsSend {
            id: arg(&mut parts),
            binary: parts.next() == Some("1"),
            data: unhex_bytes(parts.next().unwrap_or("")),
        },
        "WSX" => Op::WsClose {
            id: arg(&mut parts),
            code: parts.next().and_then(|value| value.parse().ok()).unwrap_or(1000),
            reason: unhex(parts.next().unwrap_or("")),
        },
        "MD" => Op::Media {
            id: arg(&mut parts),
            command: arg(&mut parts),
            value: unhex(parts.next().unwrap_or("")),
        },
        "RAF" => Op::Raf(parts.next() == Some("1")),
        "CV" => Op::Canvas {
            id: arg(&mut parts),
            command: arg(&mut parts),
            // A canvas command takes a handful of numbers; cap the tail so a
            // hostile line cannot amplify one wire line into thousands of
            // separate String allocations.
            args: parts.take(16).map(String::from).collect(),
        },
        "Q" => match parts.next().unwrap_or("") {
            "rect" => Op::QueryRect(arg(&mut parts)),
            "canvas" => Op::QueryCanvas { id: arg(&mut parts), command: arg(&mut parts), args: parts.take(16).map(String::from).collect() },
            "viewport" => Op::QueryViewport,
            "scroll" => Op::QueryScroll(parts.next().and_then(|value| value.parse().ok()).unwrap_or(0)),
            "storage" => Op::QueryStorage {
                kind: arg(&mut parts),
                op: arg(&mut parts),
                key: unhex(parts.next().unwrap_or("")),
                value: unhex(parts.next().unwrap_or("")),
            },
            "cookie" => {
                if parts.next() == Some("set") {
                    Op::SetCookie(unhex(parts.next().unwrap_or("")))
                } else {
                    Op::QueryCookie
                }
            }
            "resolve" => Op::QueryResolve { base: unhex(parts.next().unwrap_or("")), spec: unhex(parts.next().unwrap_or("")) },
            _ => return None,
        },
        "DONE" => Op::Done,
        _ => return None,
    })
}

fn hex(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 2);
    for byte in value.as_bytes() {
        out.push(char::from_digit((byte >> 4) as u32, 16).unwrap_or('0'));
        out.push(char::from_digit((byte & 0xf) as u32, 16).unwrap_or('0'));
    }
    out
}

/// A live shell process and the protocol text it has produced but not yet
/// delivered. Only the browser's event loop reads it; waiting never blocks the
/// UI thread.
pub struct Session {
    job: crate::process::Job,
    buffer: String,
    started_ms: u64,
    ready: bool,
    pub exited: bool,
}

impl Session {
    pub fn start(source: &str) -> Result<Session, String> {
        #[cfg(feature = "legacy-desktop")]
        {
            let _ = source;
            return Err(String::from("JavaScript needs the isolated browser process; it is unavailable in --legacy mode"));
        }
        #[cfg(not(feature = "legacy-desktop"))]
        {
            crate::log::info!("browser", "js helper read start path={HELPER_PATH}");
            let started = crate::time::uptime_ms();
            let info =
                stoat_rt::stat(HELPER_PATH).map_err(|error| format!("SpiderMonkey helper is not installed at {HELPER_PATH}: {error:?}"))?;
            crate::log::info!("browser", "js helper stat size={} allocating", info.size);
            let mut bytes = alloc::vec![0u8; info.size as usize];
            crate::log::info!("browser", "js helper buffer allocated in {} ms; reading", crate::time::uptime_ms().saturating_sub(started));
            let read =
                stoat_rt::read_file(HELPER_PATH, &mut bytes).map_err(|error| format!("SpiderMonkey helper read failed: {error:?}"))?;
            if read > bytes.len() {
                return Err(String::from("SpiderMonkey helper read overflow"));
            }
            bytes.truncate(read);
            crate::log::info!(
                "browser",
                "js helper read {} bytes in {} ms; hashing",
                bytes.len(),
                crate::time::uptime_ms().saturating_sub(started)
            );
            let digest: [u8; 32] = Sha256::digest(&bytes).into();
            crate::log::info!("browser", "js helper hash done in {} ms", crate::time::uptime_ms().saturating_sub(started));
            if digest != HELPER_SHA256 {
                return Err(String::from("SpiderMonkey helper integrity check failed (SHA-256 mismatch)"));
            }
            crate::log::info!("browser", "js helper sha256 verified; writing driver");
            crate::fs::with(|fs| fs.write_file(DRIVER_PATH, source.as_bytes()))
                .map_err(|error| format!("cannot write the JavaScript driver: {error}"))?;
            crate::log::info!("browser", "js driver written {} bytes; spawning helper", source.len());
            crate::log::info!("browser", "js sandbox root={} (no network, clipboard, window or spawn authority)", CONTENT_ROOT);
            let stage = stoat_util::exec::Stage {
                path: String::from(HELPER_PATH),
                args: alloc::vec![String::from(HELPER_PATH), String::from(DRIVER_PATH)],
            };
            // The driver is page-controlled source. The shell that parses and runs
            // it is a content process: the kernel confines it to the helper's
            // directory, gives it no capabilities and refuses raw sockets, DNS,
            // clipboard, windows and child processes. The browser keeps only the
            // two pipes it explicitly maps in, so DOM mutations must cross the
            // validated protocol boundary rather than shared memory or ambient
            // authority.
            let job = crate::process::start_job_sandboxed(&[stage], CONTENT_ROOT, None, &[], CONTENT_ROOT)?;
            Ok(Session { job, buffer: String::new(), started_ms: crate::time::uptime_ms(), ready: false, exited: false })
        }
    }

    pub fn elapsed_ms(&self) -> u64 {
        crate::time::uptime_ms().saturating_sub(self.started_ms)
    }

    /// Sends one browser-originated event to the shell. The target is the
    /// node id chosen by the browser's real layout hit test.
    pub fn send_event(&mut self, kind: &str, node: &str, key: &str) {
        let command = format!("E|{kind}|{node}|{}|0|0|{}\n", hex(key), self.elapsed_ms());
        self.job.send(command.as_bytes());
    }

    pub fn send_tick(&mut self, now_ms: u64) {
        let command = format!("T|{now_ms}\n");
        self.job.send(command.as_bytes());
    }

    /// One animation frame, delivered from the compositor's present path. The
    /// timestamp is the shell's elapsed time at that paint, so callbacks see a
    /// monotonic clock that advances once per presented frame.
    pub fn send_frame(&mut self, timestamp_ms: u64) {
        let command = format!("F|{timestamp_ms}\n");
        self.job.send(command.as_bytes());
    }

    /// Answers a synchronous layout query. The helper is blocked in
    /// `readline`, so this response must be written immediately rather than
    /// queued behind the next browser frame.
    pub fn send_raw(&mut self, line: &str) {
        self.job.send(line.as_bytes());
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
        if self.buffer.len() > MAX_BUFFER_BYTES {
            self.exited = true;
            self.job.kill();
            ops.push(Op::Error(format!("JavaScript protocol buffer exceeded {MAX_BUFFER_BYTES} bytes; the content process was killed")));
            self.buffer.clear();
            return (ops, true);
        }
        while let Some(at) = self.buffer.find('\n') {
            if at > MAX_LINE_BYTES {
                self.exited = true;
                self.job.kill();
                ops.push(Op::Error(format!("JavaScript protocol line exceeded {MAX_LINE_BYTES} bytes; the content process was killed")));
                self.buffer.clear();
                return (ops, true);
            }
            let line: String = self.buffer.drain(..=at).collect();
            if let Some(op) = parse(line.trim_end_matches(['\r', '\n'])) {
                if op == Op::Ready {
                    self.ready = true;
                }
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

    /// Only startup is bounded. A ready shell may legitimately sit idle for
    /// minutes waiting for a timer or input, and its separate process cannot
    /// block the browser's painting or event loop.
    pub fn timed_out(&self) -> bool {
        !self.exited && !self.ready && crate::time::uptime_ms().saturating_sub(self.started_ms) > TIMEOUT_MS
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
        let source = driver(&doc, &scripts, "http://example.com/").expect("driver");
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
        assert_eq!(parse("__TB|READY|"), Some(Op::Ready));
        assert_eq!(parse("__TB|WAKE|250"), Some(Op::Wake(Some(250))));
        assert_eq!(parse("__TB|WAKE|"), Some(Op::Wake(None)));
        assert_eq!(parse("__TB|Q|rect|12"), Some(Op::QueryRect(String::from("12"))));
        assert_eq!(parse("__TB|Q|viewport|"), Some(Op::QueryViewport));
        assert_eq!(parse("__TB|Q|scroll|320"), Some(Op::QueryScroll(320)));
        assert_eq!(parse("__TB|RAF|1"), Some(Op::Raf(true)));
        assert_eq!(parse("__TB|RAF|0"), Some(Op::Raf(false)));
        assert_eq!(parse("__TB|AB|7"), Some(Op::Abort(String::from("7"))));
        assert_eq!(
            parse("__TB|WS|9|77733a2f2f782f6563686f|63686174"),
            Some(Op::Ws { id: String::from("9"), url: String::from("ws://x/echo"), protocols: String::from("chat") })
        );
        assert_eq!(
            parse("__TB|WSS|9|0|6869"),
            Some(Op::WsSend { id: String::from("9"), binary: false, data: b"hi".to_vec() })
        );
        assert_eq!(
            parse("__TB|WSX|9|1000|627965"),
            Some(Op::WsClose { id: String::from("9"), code: 1000, reason: String::from("bye") })
        );
        assert_eq!(
            parse("__TB|MD|12|volume|3530"),
            Some(Op::Media { id: String::from("12"), command: String::from("volume"), value: String::from("50") })
        );
        assert_eq!(
            parse("__TB|FETCH|3|f|474554|687474703a2f2f78||"),
            Some(Op::Fetch {
                id: String::from("3"),
                kind: String::from("f"),
                method: String::from("GET"),
                url: String::from("http://x"),
                headers: String::new(),
                body: Vec::new(),
                credentials: String::new(),
            })
        );
        // The credentials mode is the last field, so a driver that predates it
        // reads as an empty (same-origin) mode instead of shifting the body.
        assert_eq!(
            parse("__TB|FETCH|4|x|504f5354|687474703a2f2f78|||include"),
            Some(Op::Fetch {
                id: String::from("4"),
                kind: String::from("x"),
                method: String::from("POST"),
                url: String::from("http://x"),
                headers: String::new(),
                body: Vec::new(),
                credentials: String::from("include"),
            })
        );
        assert_eq!(
            parse("__TB|Q|storage|local|set|6b|76"),
            Some(Op::QueryStorage {
                kind: String::from("local"),
                op: String::from("set"),
                key: String::from("k"),
                value: String::from("v")
            })
        );
        assert_eq!(parse("__TB|Q|cookie|"), Some(Op::QueryCookie));
        assert_eq!(parse("__TB|Q|cookie|set|613d62"), Some(Op::SetCookie(String::from("a=b"))));
        assert_eq!(parse("__TB|DONE|"), Some(Op::Done));
    }

    #[test]
    fn driver_recognizes_module_scripts_and_native_module_api() {
        let doc = super::super::html::parse(
            "<body><script type=module src=/a.js></script><script>var classic=1</script><script type=module>import {x} from './b.js'</script></body>",
        );
        let (scripts, queued) = collect(&doc, &Url::parse("http://example.com/page.html").expect("url"));
        assert_eq!(scripts.len(), 3);
        assert!(scripts[0].module);
        assert!(!scripts[1].module);
        assert!(scripts[2].module);
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].without_fragment(), "http://example.com/a.js");
        let source = driver(&doc, &scripts, "http://example.com/page.html").expect("driver");
        assert!(source.contains("__moduleRoots"));
        assert!(source.contains("parseModule"));
        assert!(source.contains("registerModule"));
        assert!(source.contains("moduleLink"));
        assert!(source.contains("moduleEvaluate"));
        assert!(source.contains("http://example.com/a.js"));
        assert!(source.contains("#inline-module-3"));
    }

    #[test]
    fn driver_does_not_consume_fetch_chunks_as_query_replies() {
        let doc = super::super::html::parse("<body><script>var x=1</script></body>");
        let (scripts, _) = collect(&doc, &Url::parse("http://example.com/").expect("url"));
        let source = driver(&doc, &scripts, "http://example.com/").expect("driver");
        // Fetch chunks are C|<request id>|<hex>; canvas replies are C|<value>.
        // A module resolve must never treat the former as its U reply.
        assert!(
            source.contains("if (kind === \"canvas\" && trimmed.split(\"|\").length === 2) return trimmed;"),
            "query replies must be kind-aware"
        );
        assert!(source.contains("if (trimmed) __pendingLines.push(line);"), "unrelated fetch lines must be replayed");
    }

    #[test]
    fn driver_exposes_events_timers_and_defers_scripts() {
        let doc = super::super::html::parse(
            "<body><div id=x></div><script>var early=1</script><script src=/defer.js defer></script><script src=/async.js async></script></body>",
        );
        let (scripts, _) = collect(&doc, &Url::parse("http://example.com/").expect("url"));
        assert_eq!(scripts.len(), 3);
        assert!(scripts[1].defer && !scripts[1].asynchronous);
        assert!(scripts[2].asynchronous && !scripts[2].defer);
        let source = driver(&doc, &scripts, "http://example.com/").expect("driver");
        assert!(source.contains("addEventListener"));
        assert!(source.contains("setTimeout"));
        assert!(source.contains("drainJobQueue"));
        assert!(source.contains("__dispatchInput"));
        assert!(source.contains("__loop"));
        assert!(source.contains("WAKE"));
        assert!(source.contains("__drain"));
        assert!(source.contains("defer.js"));
        assert!(source.contains("requestAnimationFrame"));
        assert!(source.contains("XMLHttpRequest"));
        assert!(source.contains("function WebSocket"));
        assert!(source.contains("__wsEvent"));
        assert!(source.contains("function __mediaElement"));
        assert!(source.contains("localStorage"));
        assert!(source.contains("AbortController"));
        assert!(source.contains("__fetchChunk"));
    }

    /// The helper is untrusted code. Its protocol parser must accept arbitrary
    /// bytes without panicking, and the line/buffer limits that `drain` enforces
    /// are part of the boundary rather than advisory constants.
    #[test]
    fn protocol_parser_survives_hostile_lines() {
        const ALPHABET: &[u8] = b"__TB|ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789|;:/\\\"'%.-_";
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..20_000 {
            let len = (next() % 600) as usize;
            let mut line = String::with_capacity(len);
            for _ in 0..len {
                line.push(ALPHABET[(next() as usize) % ALPHABET.len()] as char);
            }
            let _ = parse(&line);
        }
        // One over-long field is still bounded by the input the caller supplied;
        // `drain` refuses to accumulate more than `MAX_LINE_BYTES` before this.
        let huge = format!("__TB|LOG|{}", "61".repeat(MAX_LINE_BYTES));
        let _ = parse(&huge);
        assert!(MAX_LINE_BYTES <= MAX_BUFFER_BYTES);
    }
}
