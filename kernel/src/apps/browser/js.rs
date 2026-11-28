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
    /// Parsed from the element. The browser launches the helper after parsing,
    /// so deferred scripts are ordered after ordinary scripts and async scripts
    /// after those; async is not claimed to run at fetch completion time.
    pub defer: bool,
    pub asynchronous: bool,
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
                scripts.push(Script {
                    inline: None,
                    src: Some(url),
                    key,
                    text: None,
                    failed: false,
                    defer: doc.attr(index, "defer").is_some(),
                    asynchronous: doc.attr(index, "async").is_some(),
                });
            }
        } else {
            let text = doc.text_content(index);
            if !text.trim().is_empty() && scripts.len() < 32 {
                // `defer`/`async` do not apply to inline classic scripts.
                scripts.push(Script { inline: Some(text), src: None, key: String::new(), text: None, failed: false, defer: false, asynchronous: false });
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
  n.wrapped = w;
  return w;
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
  } else if (parts[0] === "Q") {
    return false;
  }
  return true;
}
function __loop() {
  __startupEvents();
  __emit("READY", "");
  while (true) {
    var line;
    try { line = readline(); } catch (error) { __error(error, "readline"); break; }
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
function __ask(kind, arg) {
  __emit("Q", kind, arg == null ? "" : String(arg));
  while (true) {
    var line = readline();
    if (line === null) return "";
    line = String(line).trim();
    if (line.charAt(0) === "R" || line.charAt(0) === "V" || line.charAt(0) === "S") return line;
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
  __emit("Q", "scroll", String(Math.round(top)));
  readline();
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
var window = this;
window.document = document;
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
    // Classic scripts run in page order. Deferred scripts follow the ordinary
    // batch, and async scripts follow those. The helper is launched only after
    // the browser has fetched every external script, so this is deliberately
    // not a claim that async runs at fetch completion time.
    let mut order: Vec<(usize, &Script)> = scripts.iter().enumerate().filter(|(_, s)| !s.defer && !s.asynchronous).collect();
    order.extend(scripts.iter().enumerate().filter(|(_, s)| s.defer && !s.asynchronous));
    order.extend(scripts.iter().enumerate().filter(|(_, s)| s.asynchronous));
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
    out.push_str("__loop();\n})();\n");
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
        "READY" => Op::Ready,
        "WAKE" => Op::Wake(parts.next().and_then(|value| value.parse().ok())),
        "Q" => match parts.next().unwrap_or("") {
            "rect" => Op::QueryRect(arg(&mut parts)),
            "viewport" => Op::QueryViewport,
            "scroll" => Op::QueryScroll(parts.next().and_then(|value| value.parse().ok()).unwrap_or(0)),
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
        Ok(Session { job, buffer: String::new(), started_ms: crate::time::uptime_ms(), ready: false, exited: false })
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
        while let Some(at) = self.buffer.find('\n') {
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
        assert_eq!(parse("__TB|READY|"), Some(Op::Ready));
        assert_eq!(parse("__TB|WAKE|250"), Some(Op::Wake(Some(250))));
        assert_eq!(parse("__TB|WAKE|"), Some(Op::Wake(None)));
        assert_eq!(parse("__TB|Q|rect|12"), Some(Op::QueryRect(String::from("12"))));
        assert_eq!(parse("__TB|Q|viewport|"), Some(Op::QueryViewport));
        assert_eq!(parse("__TB|Q|scroll|320"), Some(Op::QueryScroll(320)));
        assert_eq!(parse("__TB|DONE|"), Some(Op::Done));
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
        let source = driver(&doc, &scripts).expect("driver");
        assert!(source.contains("addEventListener"));
        assert!(source.contains("setTimeout"));
        assert!(source.contains("drainJobQueue"));
        assert!(source.contains("__dispatchInput"));
        assert!(source.contains("__loop"));
        assert!(source.contains("WAKE"));
        assert!(source.contains("__drain"));
        assert!(source.contains("defer.js"));
    }
}
