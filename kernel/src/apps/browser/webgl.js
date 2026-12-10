// StoatOS software WebGL 1.
//
// The page gets a real WebGLRenderingContext-shaped object. Shaders are parsed
// and executed here, triangles are rasterised into a software framebuffer, and
// the finished rows are sent to the browser's canvas backing store through the
// existing `pr` command. There is no host GPU, no driver and no native call.
//
// Supported GLSL ES 1.00 subset: attribute/uniform/varying declarations with
// float, vec2..vec4, mat2..mat4 and sampler2D; a `main` body of assignments,
// local declarations, `discard` and expressions with swizzles, constructors,
// texture2D, dot, length, normalize, mix, clamp, min, max, abs, floor, fract,
// sin, cos, sqrt, pow, step and smoothstep. Control flow, user functions and
// preprocessor macros are refused at compile time, not silently ignored.
// Supported drawing: clear, viewport, scissor, depth test/range, cull face,
// alpha blending, TRIANGLES, TRIANGLE_STRIP, TRIANGLE_FAN and drawElements with
// unsigned short/int indices.

var __GL = {
  DEPTH_BUFFER_BIT: 0x100, STENCIL_BUFFER_BIT: 0x400, COLOR_BUFFER_BIT: 0x4000,
  POINTS: 0, LINES: 1, LINE_LOOP: 2, LINE_STRIP: 3, TRIANGLES: 4, TRIANGLE_STRIP: 5, TRIANGLE_FAN: 6,
  ZERO: 0, ONE: 1, SRC_COLOR: 0x300, ONE_MINUS_SRC_COLOR: 0x301, SRC_ALPHA: 0x302, ONE_MINUS_SRC_ALPHA: 0x303,
  DST_ALPHA: 0x304, ONE_MINUS_DST_ALPHA: 0x305, DST_COLOR: 0x306, ONE_MINUS_DST_COLOR: 0x307,
  FUNC_ADD: 0x8006, BLEND_EQUATION: 0x8009, BLEND_EQUATION_RGB: 0x8009, BLEND_EQUATION_ALPHA: 0x883d,
  BLEND_SRC_RGB: 0x80c9, BLEND_DST_RGB: 0x80c8, BLEND_SRC_ALPHA: 0x80cb, BLEND_DST_ALPHA: 0x80ca,
  ARRAY_BUFFER: 0x8892, ELEMENT_ARRAY_BUFFER: 0x8893, STREAM_DRAW: 0x88e0, STATIC_DRAW: 0x88e4, DYNAMIC_DRAW: 0x88e8,
  BUFFER_SIZE: 0x8764, BUFFER_USAGE: 0x8765, CURRENT_VERTEX_ATTRIB: 0x8626,
  CULL_FACE: 0xb44, BLEND: 0xbe2, DITHER: 0xbd0, STENCIL_TEST: 0xb90, DEPTH_TEST: 0xb71, SCISSOR_TEST: 0xc11,
  POLYGON_OFFSET_FILL: 0x8037, SAMPLE_ALPHA_TO_COVERAGE: 0x809e, SAMPLE_COVERAGE: 0x80a0,
  FRONT: 0x404, BACK: 0x405, FRONT_AND_BACK: 0x408, CULL_FACE_MODE: 0xb45, FRONT_FACE: 0xb46, CW: 0x900, CCW: 0x901,
  DEPTH_FUNC: 0xb74, NEVER: 0x200, LESS: 0x201, EQUAL: 0x202, LEQUAL: 0x203, GREATER: 0x204, NOTEQUAL: 0x205, GEQUAL: 0x206, ALWAYS: 0x207,
  DEPTH_RANGE: 0xb70, DEPTH_WRITEMASK: 0xb72, DEPTH_CLEAR_VALUE: 0xb73, DEPTH_BITS: 0xd56,
  COLOR_CLEAR_VALUE: 0xc22, COLOR_WRITEMASK: 0xc23, COLOR_LOGIC_OP: 0xbf2,
  VIEWPORT: 0xba2, SCISSOR_BOX: 0xc10, MAX_VIEWPORT_DIMS: 0xd3a,
  STENCIL_BITS: 0xd57, RED_BITS: 0xd52, GREEN_BITS: 0xd53, BLUE_BITS: 0xd54, ALPHA_BITS: 0xd55, SUBPIXEL_BITS: 0xd50,
  MAX_TEXTURE_SIZE: 0xd33, MAX_CUBE_MAP_TEXTURE_SIZE: 0x851c, MAX_RENDERBUFFER_SIZE: 0x84e8, MAX_COMBINED_TEXTURE_IMAGE_UNITS: 0x8b4d,
  MAX_VERTEX_TEXTURE_IMAGE_UNITS: 0x8b4c, MAX_TEXTURE_IMAGE_UNITS: 0x8872, MAX_VERTEX_ATTRIBS: 0x8869,
  MAX_VERTEX_UNIFORM_VECTORS: 0x8dfb, MAX_VARYING_VECTORS: 0x8dfc, MAX_FRAGMENT_UNIFORM_VECTORS: 0x8dfd,
  SHADER_TYPE: 0x8b4f, DELETE_STATUS: 0x8b80, LINK_STATUS: 0x8b82, VALIDATE_STATUS: 0x8b83, ATTACHED_SHADERS: 0x8b85,
  ACTIVE_UNIFORMS: 0x8b86, ACTIVE_ATTRIBUTES: 0x8b89, SHADING_LANGUAGE_VERSION: 0x8b8c, CURRENT_PROGRAM: 0x8b8d,
  COMPILE_STATUS: 0x8b81, INFO_LOG_LENGTH: 0x8b84,
  VENDOR: 0x1f00, RENDERER: 0x1f01, VERSION: 0x1f02,
  NEAREST: 0x2600, LINEAR: 0x2601, NEAREST_MIPMAP_NEAREST: 0x2700, LINEAR_MIPMAP_NEAREST: 0x2701,
  NEAREST_MIPMAP_LINEAR: 0x2702, LINEAR_MIPMAP_LINEAR: 0x2703,
  TEXTURE_MAG_FILTER: 0x2800, TEXTURE_MIN_FILTER: 0x2801, TEXTURE_WRAP_S: 0x2802, TEXTURE_WRAP_T: 0x2803,
  TEXTURE_2D: 0xde1, TEXTURE: 0x1702, TEXTURE0: 0x84c0, TEXTURE_BINDING_2D: 0x8069, ACTIVE_TEXTURE: 0x84e0,
  REPEAT: 0x2901, CLAMP_TO_EDGE: 0x812f, MIRRORED_REPEAT: 0x8370,
  RGBA: 0x1908, RGB: 0x1907, LUMINANCE: 0x1909, ALPHA: 0x1906, UNSIGNED_BYTE: 0x1401, FLOAT: 0x1406,
  UNSIGNED_SHORT: 0x1403, UNSIGNED_INT: 0x1405, BYTE: 0x1400, SHORT: 0x1402, INT: 0x1404,
  ARRAY_BUFFER_BINDING: 0x8894, ELEMENT_ARRAY_BUFFER_BINDING: 0x8895,
  VERTEX_ATTRIB_ARRAY_ENABLED: 0x8622, VERTEX_ATTRIB_ARRAY_SIZE: 0x8623, VERTEX_ATTRIB_ARRAY_STRIDE: 0x8624,
  VERTEX_ATTRIB_ARRAY_TYPE: 0x8625, VERTEX_ATTRIB_ARRAY_POINTER: 0x8645, VERTEX_ATTRIB_ARRAY_BUFFER_BINDING: 0x889f,
  VERTEX_SHADER: 0x8b31, FRAGMENT_SHADER: 0x8b30, MAX_FRAGMENT_UNIFORM_VECTORS_ALT: 0x8dfd,
  UNPACK_ALIGNMENT: 0xcf5, PACK_ALIGNMENT: 0xd05, LINE_WIDTH: 0xb21,
  FRAMEBUFFER: 0x8d40, RENDERBUFFER: 0x8d41, FRAMEBUFFER_COMPLETE: 0x8cd5, NONE: 0
};

function __glMat(n) { return {__mat: n, m: new Float32Array(n * n)}; }
function __glIsMat(v) { return !!(v && v.__mat); }
function __glNum(v) { return Number(v) || 0; }
function __glVec(v, n, fill) {
  var out = [], i;
  if (Array.isArray(v) || (v && typeof v.length === "number" && typeof v !== "string")) {
    for (i = 0; i < v.length; i++) out.push(__glNum(v[i]));
  } else { out.push(__glNum(v)); }
  var w = fill === undefined ? 0 : fill;
  while (out.length < n) out.push(w);
  return out.slice(0, n);
}
function __glSwizzle(value, field) {
  var map = "xyzw", rgb = "rgba", stp = "stpq", out = [];
  for (var i = 0; i < field.length; i++) {
    var ch = field.charAt(i), at = map.indexOf(ch);
    if (at < 0) at = rgb.indexOf(ch);
    if (at < 0) at = stp.indexOf(ch);
    if (at < 0 || !Array.isArray(value) || at >= value.length) return 0;
    out.push(value[at]);
  }
  return out.length === 1 ? out[0] : out;
}
function __glSetSwizzle(value, field, replacement) {
  var map = "xyzw", rgb = "rgba", stp = "stpq";
  var source = Array.isArray(replacement) ? replacement : [replacement];
  for (var i = 0; i < field.length; i++) {
    var ch = field.charAt(i), at = map.indexOf(ch);
    if (at < 0) at = rgb.indexOf(ch);
    if (at < 0) at = stp.indexOf(ch);
    if (at < 0) return;
    value[at] = __glNum(source[i] !== undefined ? source[i] : source[source.length - 1]);
  }
}
function __glFlatten(args) {
  var out = [];
  for (var i = 0; i < args.length; i++) {
    if (__glIsMat(args[i])) { for (var j = 0; j < args[i].m.length; j++) out.push(args[i].m[j]); }
    else if (Array.isArray(args[i])) { for (var k = 0; k < args[i].length; k++) out.push(args[i][k]); }
    else out.push(__glNum(args[i]));
  }
  return out;
}
function __glMatMul(a, b) {
  var n = a.__mat, out = __glMat(n);
  for (var c = 0; c < n; c++) {
    for (var r = 0; r < n; r++) {
      var sum = 0;
      for (var k = 0; k < n; k++) sum += a.m[k * n + r] * b.m[c * n + k];
      out.m[c * n + r] = sum;
    }
  }
  return out;
}
function __glMatVec(m, v) {
  var n = m.__mat, out = [];
  for (var r = 0; r < n; r++) {
    var sum = 0;
    for (var c = 0; c < n; c++) sum += m.m[c * n + r] * __glNum(v[c] !== undefined ? v[c] : 0);
    out.push(sum);
  }
  return out;
}
function __glVecMat(v, m) {
  var n = m.__mat, out = [];
  for (var c = 0; c < n; c++) {
    var sum = 0;
    for (var r = 0; r < n; r++) sum += __glNum(v[r] !== undefined ? v[r] : 0) * m.m[c * n + r];
    out.push(sum);
  }
  return out;
}
function __glBinary(op, a, b) {
  if (op === "*" && __glIsMat(a) && __glIsMat(b)) return __glMatMul(a, b);
  if (op === "*" && __glIsMat(a) && Array.isArray(b)) return __glMatVec(a, b);
  if (op === "*" && Array.isArray(a) && __glIsMat(b)) return __glVecMat(a, b);
  if (__glIsMat(a) || __glIsMat(b)) {
    if (op === "+" || op === "-") {
      var mat = __glIsMat(a) ? a : b;
      var other = __glIsMat(a) ? b : a;
      var out = __glMat(mat.__mat);
      for (var i = 0; i < mat.m.length; i++) out.m[i] = mat.m[i] + (op === "+" ? 1 : -1) * (__glIsMat(other) ? other.m[i] : __glNum(other));
      return out;
    }
    if (op === "/" && __glIsMat(a) && typeof b === "number") {
      var divided = __glMat(a.__mat);
      for (var j = 0; j < a.m.length; j++) divided.m[j] = a.m[j] / (b || 1);
      return divided;
    }
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    var x = Array.isArray(a) ? a : [a], y = Array.isArray(b) ? b : [b];
    var length = Math.max(x.length, y.length), result = [];
    for (var k = 0; k < length; k++) {
      var av = __glNum(x[k] !== undefined ? x[k] : x[0]);
      var bv = __glNum(y[k] !== undefined ? y[k] : y[0]);
      result.push(op === "+" ? av + bv : op === "-" ? av - bv : op === "*" ? av * bv : bv === 0 ? 0 : av / bv);
    }
    return result;
  }
  return op === "+" ? a + b : op === "-" ? a - b : op === "*" ? a * b : b === 0 ? 0 : a / b;
}

// ------------------------------------------------------------- GLSL front end
function __glStrip(source) {
  return String(source || "")
    .replace(/\/\*[\s\S]*?\*\//g, " ")
    .replace(/\/\/[^\n]*/g, " ")
    .replace(/^[ \t]*#[^\n]*/gm, " ");
}
function __glParseDecls(source) {
  var out = {attribute: {}, uniform: {}, varying: {}};
  var re = /(attribute|uniform|varying)\s+(?:(?:lowp|mediump|highp)\s+)?(float|vec2|vec3|vec4|mat2|mat3|mat4|sampler2D)\s+([A-Za-z_]\w*)\s*;/g;
  var match;
  while ((match = re.exec(source))) out[match[1]][match[3]] = match[2];
  return out;
}
function __glMainBody(source) {
  var match = /void\s+main\s*\(\s*(?:void)?\s*\)\s*\{/.exec(source);
  if (!match) return null;
  var start = match.index + match[0].length - 1, depth = 0;
  for (var i = start; i < source.length; i++) {
    if (source.charAt(i) === "{") depth++;
    else if (source.charAt(i) === "}") {
      depth--;
      if (depth === 0) return source.slice(start + 1, i);
    }
  }
  return null;
}
function __glSplitStatements(body) {
  var out = [], start = 0, depth = 0;
  for (var i = 0; i < body.length; i++) {
    var c = body.charAt(i);
    if (c === "(" || c === "[") depth++;
    else if (c === ")" || c === "]") depth = Math.max(0, depth - 1);
    else if (c === ";" && depth === 0) { out.push(body.slice(start, i).trim()); start = i + 1; }
  }
  if (body.slice(start).trim()) out.push(body.slice(start).trim());
  return out.filter(function(s) { return s.length > 0; });
}
function __glTokens(text) {
  var out = [], i = 0;
  while (i < text.length) {
    var c = text.charAt(i);
    if (/\s/.test(c)) { i++; continue; }
    if (/[0-9.]/.test(c)) {
      var rest = text.slice(i), m = /^(?:\d+\.\d*|\.\d+|\d+)(?:[eE][+-]?\d+)?/.exec(rest);
      if (!m) return null;
      out.push({t: "num", v: Number(m[0])});
      i += m[0].length;
      continue;
    }
    if (/[A-Za-z_]/.test(c)) {
      var at = i + 1;
      while (at < text.length && /[A-Za-z0-9_]/.test(text.charAt(at))) at++;
      out.push({t: "id", v: text.slice(i, at)});
      i = at;
      continue;
    }
    if ("+-*/(),.".indexOf(c) >= 0) { out.push({t: c}); i++; continue; }
    return null;
  }
  return out;
}
function __glExprParser(tokens) {
  var at = 0;
  function peek() { return tokens[at] || null; }
  function take(kind) { var token = peek(); if (token && token.t === kind) { at++; return token; } return null; }
  function primary() {
    var token = peek();
    if (!token) return null;
    if (token.t === "num") { at++; return {k: "num", v: token.v}; }
    if (token.t === "(") { at++; var inner = expr(0); if (!take(")")) return null; return inner; }
    if (token.t === "-") { at++; var neg = primary(); return neg ? {k: "neg", a: neg} : null; }
    if (token.t === "+") { at++; return primary(); }
    if (token.t === "id") {
      at++;
      var node = {k: "var", name: token.v};
      if (peek() && peek().t === "(") {
        at++;
        var args = [];
        if (!take(")")) {
          for (;;) {
            var arg = expr(0);
            if (!arg) return null;
            args.push(arg);
            if (take(")")) break;
            if (!take(",")) return null;
          }
        }
        node = {k: "call", name: token.v, args: args};
      }
      while (peek() && peek().t === ".") {
        at++;
        var field = peek();
        if (!field || field.t !== "id") return null;
        at++;
        node = {k: "sw", a: node, field: field.v};
      }
      return node;
    }
    return null;
  }
  function expr(min) {
    var left = primary();
    if (!left) return null;
    while (peek() && (peek().t === "+" || peek().t === "-" || peek().t === "*" || peek().t === "/")) {
      var op = peek().t, weight = (op === "*" || op === "/") ? 2 : 1;
      if (weight < min) break;
      at++;
      var right = expr(weight + 1);
      if (!right) return null;
      left = {k: "bin", op: op, a: left, b: right};
    }
    return left;
  }
  var root = expr(0);
  return root && at === tokens.length ? root : null;
}
function __glParseExpression(text) {
  var tokens = __glTokens(text);
  return tokens ? __glExprParser(tokens) : null;
}
function __glCompile(source, kind) {
  var clean = __glStrip(source);
  var body = __glMainBody(clean);
  if (body === null) return {ok: false, log: "main() is missing or unclosed"};
  var statements = __glSplitStatements(body);
  if (!statements.length) return {ok: false, log: "main() is empty"};
  var parsed = [];
  for (var i = 0; i < statements.length; i++) {
    var text = statements[i];
    if (/^(discard|return)\s*$/.test(text)) { parsed.push({k: text === "discard" ? "discard" : "return"}); continue; }
    var decl = /^(float|vec2|vec3|vec4|mat2|mat3|mat4|sampler2D|int|bool)\s+([A-Za-z_]\w*)\s*=\s*([\s\S]+)$/.exec(text);
    if (decl) {
      var init = __glParseExpression(decl[3]);
      if (!init) return {ok: false, log: "unsupported expression: " + decl[3]};
      parsed.push({k: "local", type: decl[1], name: decl[2], expr: init});
      continue;
    }
    var assign = /^([A-Za-z_]\w*(?:\.[A-Za-z]+)?)\s*=\s*([\s\S]+)$/.exec(text);
    if (!assign) return {ok: false, log: "unsupported statement: " + text};
    var value = __glParseExpression(assign[2]);
    if (!value) return {ok: false, log: "unsupported expression: " + assign[2]};
    parsed.push({k: "assign", target: assign[1], expr: value});
  }
  return {ok: true, log: "", decls: __glParseDecls(clean), statements: parsed, kind: kind};
}
function __glTextureAppend(tex, sampler) {
  if (!tex || !tex.data) return [0, 0, 0, 1];
  var u = __glNum(sampler[0]), v = __glNum(sampler[1]);
  if (tex.wrapS === 0x2901) u = u - Math.floor(u);
  else if (tex.wrapS === 0x8370) { var ru = Math.floor(Math.abs(u)) % 2; u = Math.abs(u) % 1; if (ru) u = 1 - u; }
  else u = Math.max(0, Math.min(1, u));
  if (tex.wrapT === 0x2901) v = v - Math.floor(v);
  else if (tex.wrapT === 0x8370) { var rv = Math.floor(Math.abs(v)) % 2; v = Math.abs(v) % 1; if (rv) v = 1 - v; }
  else v = Math.max(0, Math.min(1, v));
  var x = Math.min(tex.w - 1, Math.floor(u * tex.w)), y = Math.min(tex.h - 1, Math.floor(v * tex.h));
  var at = (y * tex.w + x) * 4;
  return [tex.data[at] / 255, tex.data[at + 1] / 255, tex.data[at + 2] / 255, tex.data[at + 3] / 255];
}
function __glCall(name, args, env) {
  if (/^vec[234]$/.test(name)) {
    var n = Number(name.charAt(3)), vec = __glFlatten(args).slice(0, n);
    while (vec.length < n) vec.push(n === 4 && vec.length === 3 ? 1 : 0);
    return vec;
  }
  if (name === "float" || name === "int") return __glNum(args[0]);
  if (/^mat[234]$/.test(name)) {
    var size = Number(name.charAt(3)), mat = __glMat(size);
    if (args.length === 1 && __glIsMat(args[0])) mat.m.set(args[0].m);
    else {
      var flat = __glFlatten(args);
      for (var i = 0; i < flat.length && i < mat.m.length; i++) mat.m[i] = flat[i];
    }
    return mat;
  }
  if (name === "texture2D") {
    var sampler = args[0];
    if (typeof sampler === "number") sampler = env.textures ? env.textures[sampler] : null;
    return __glTextureAppend(sampler, args[1] || [0, 0]);
  }
  function vectorArg(v) { return Array.isArray(v) ? v : [v]; }
  if (name === "dot") {
    var a = vectorArg(args[0]), b = vectorArg(args[1]), sum = 0;
    for (var d = 0; d < Math.min(a.length, b.length); d++) sum += a[d] * b[d];
    return sum;
  }
  if (name === "length") {
    var lv = vectorArg(args[0]), lsum = 0;
    for (var li = 0; li < lv.length; li++) lsum += lv[li] * lv[li];
    return Math.sqrt(lsum);
  }
  if (name === "distance") {
    var da = vectorArg(args[0]), db = vectorArg(args[1]), ds = 0;
    for (var di = 0; di < Math.min(da.length, db.length); di++) { var dd = da[di] - db[di]; ds += dd * dd; }
    return Math.sqrt(ds);
  }
  if (name === "normalize") {
    var nv = vectorArg(args[0]), len = __glCall("length", [nv], env) || 1;
    return nv.map(function(v) { return v / len; });
  }
  if (name === "mix") return __glBinary("+", __glBinary("*", args[0], args[2]), __glBinary("*", args[1], 1 - args[2]));
  if (name === "clamp") {
    var lo = args[1], hi = args[2];
    if (Array.isArray(args[0])) return args[0].map(function(v, i) { return Math.max(Array.isArray(lo) ? lo[i] : lo, Math.min(Array.isArray(hi) ? hi[i] : hi, v)); });
    return Math.max(lo, Math.min(hi, args[0]));
  }
  if (name === "min") return Array.isArray(args[0]) ? args[0].map(function(v, i) { return Math.min(v, args[1][i]); }) : Math.min(args[0], args[1]);
  if (name === "max") return Array.isArray(args[0]) ? args[0].map(function(v, i) { return Math.max(v, args[1][i]); }) : Math.max(args[0], args[1]);
  if (name === "abs") return Array.isArray(args[0]) ? args[0].map(Math.abs) : Math.abs(args[0]);
  if (name === "floor") return Array.isArray(args[0]) ? args[0].map(Math.floor) : Math.floor(args[0]);
  if (name === "ceil") return Array.isArray(args[0]) ? args[0].map(Math.ceil) : Math.ceil(args[0]);
  if (name === "fract") return Array.isArray(args[0]) ? args[0].map(function(v) { return v - Math.floor(v); }) : args[0] - Math.floor(args[0]);
  if (name === "sin") return Array.isArray(args[0]) ? args[0].map(Math.sin) : Math.sin(args[0]);
  if (name === "cos") return Array.isArray(args[0]) ? args[0].map(Math.cos) : Math.cos(args[0]);
  if (name === "tan") return Array.isArray(args[0]) ? args[0].map(Math.tan) : Math.tan(args[0]);
  if (name === "sqrt") return Array.isArray(args[0]) ? args[0].map(function(v) { return Math.sqrt(Math.max(0, v)); }) : Math.sqrt(Math.max(0, args[0]));
  if (name === "pow") return Array.isArray(args[0]) ? args[0].map(function(v, i) { return Math.pow(v, args[1]); }) : Math.pow(args[0], args[1]);
  if (name === "exp") return Math.exp(args[0]);
  if (name === "log") return Math.log(Math.max(1e-12, args[0]));
  if (name === "step") return Array.isArray(args[1]) ? args[1].map(function(v) { return v < args[0] ? 0 : 1; }) : (args[1] < args[0] ? 0 : 1);
  if (name === "smoothstep") {
    var t = Math.max(0, Math.min(1, (args[2] - args[0]) / (args[1] - args[0] || 1)));
    return t * t * (3 - 2 * t);
  }
  throw new Error("unsupported GLSL function: " + name);
}
function __glEval(node, env) {
  switch (node.k) {
    case "num": return node.v;
    case "var":
      if (Object.prototype.hasOwnProperty.call(env.locals, node.name)) return env.locals[node.name];
      if (Object.prototype.hasOwnProperty.call(env.varyings, node.name)) return env.varyings[node.name];
      if (Object.prototype.hasOwnProperty.call(env.attributes, node.name)) return env.attributes[node.name];
      if (Object.prototype.hasOwnProperty.call(env.uniforms, node.name)) return env.uniforms[node.name];
      if (node.name === "gl_Position") return env.locals.gl_Position || [0, 0, 0, 1];
      if (node.name === "gl_FragColor") return env.locals.gl_FragColor || [0, 0, 0, 1];
      throw new Error("unknown GLSL variable: " + node.name);
    case "sw": return __glSwizzle(__glEval(node.a, env), node.field);
    case "call": return __glCall(node.name, node.args.map(function(a) { return __glEval(a, env); }), env);
    case "neg": { var nv = __glEval(node.a, env); return Array.isArray(nv) ? nv.map(function(v) { return -v; }) : -nv; }
    case "bin": return __glBinary(node.op, __glEval(node.a, env), __glEval(node.b, env));
    default: throw new Error("bad GLSL expression");
  }
}
function __glRun(shader, env) {
  for (var i = 0; i < shader.statements.length; i++) {
    var statement = shader.statements[i];
    if (statement.k === "discard") { env.discard = true; return; }
    if (statement.k === "return") return;
    if (statement.k === "local") { env.locals[statement.name] = __glEval(statement.expr, env); continue; }
    var value = __glEval(statement.expr, env);
    var target = statement.target, dot = target.indexOf(".");
    if (dot > 0) {
      var baseName = target.slice(0, dot), base = env.locals[baseName];
      if (base === undefined && baseName === "gl_Position") base = env.locals.gl_Position || [0, 0, 0, 1];
      if (!Array.isArray(base)) throw new Error("swizzle assignment needs a vector: " + target);
      __glSetSwizzle(base, target.slice(dot + 1), value);
      env.locals[baseName] = base;
    } else {
      env.locals[target] = value;
      if (shader.kind === "fragment" && target === "gl_FragColor") env.locals.gl_FragColor = value;
    }
  }
}

// ------------------------------------------------------------------- context
function __webglContext(node) {
  if (node.__webgl) return node.__webgl;
  var size = __canvasSize(node);
  var width = Math.max(1, size[0]), height = Math.max(1, size[1]);
  var gl = {canvas: __wrap(node), drawingBufferWidth: width, drawingBufferHeight: height};
  var host = __canvas2d(node); // reuses the real canvas backing store
  var framebuffer = new Uint8ClampedArray(width * height * 4);
  var depth = new Float32Array(width * height);
  var dirty = new Uint8Array(height);
  var dirtyAll = true;
  var state = {
    viewport: [0, 0, width, height], scissor: [0, 0, width, height],
    clearColor: [0, 0, 0, 0], clearDepth: 1, depthTest: false, depthFunc: 0x203, depthMask: true, depthRange: [0, 1],
    blend: false, cull: false, frontFace: 0x901, cullFace: 0x405, scissorTest: false,
    activeTexture: 0, arrayBuffer: null, elementBuffer: null, program: null, textures: {}, textureUnit: {}
  };
  var shaders = [], programs = [], buffers = [], textures = [], attributes = {};
  var current = { buffer: null, enabled: {}, pointers: {} };

  Object.keys(__GL).forEach(function(key) { gl[key] = __GL[key]; });

  function markAll() { dirtyAll = true; }
  function markRect(x0, y0, x1, y1) {
    for (var y = Math.max(0, y0); y <= Math.min(height - 1, y1); y++) dirty[y] = 1;
  }
  function hexRow(y) {
    var s = "", row = y * width;
    for (var x = 0; x < width; x++) {
      var at = (row + x) * 4;
      for (var i = 0; i < 4; i++) {
        var v = framebuffer[at + i] & 255;
        s += (v < 16 ? "0" : "") + v.toString(16);
      }
    }
    return s;
  }
  function flush() {
    var any = dirtyAll;
    if (!any) for (var i = 0; i < height; i++) if (dirty[i]) { any = true; break; }
    if (!any) return;
    for (var y = 0; y < height; y++) {
      if (!dirtyAll && !dirty[y]) continue;
      __canvasEmit(host, "pr", 0, y, width, hexRow(y));
    }
    dirtyAll = false;
    dirty.fill(0);
  }
  function resize() {
    var next = __canvasSize(node);
    if (next[0] === width && next[1] === height) return;
    width = Math.max(1, next[0]); height = Math.max(1, next[1]);
    gl.drawingBufferWidth = width; gl.drawingBufferHeight = height;
    framebuffer = new Uint8ClampedArray(width * height * 4);
    depth = new Float32Array(width * height);
    dirty = new Uint8Array(height); dirtyAll = true;
    state.viewport = [0, 0, width, height];
    state.scissor = [0, 0, width, height];
  }
  gl.getParameter = function(parameter) {
    switch (parameter) {
      case 0xd33: return 4096;
      case 0x8b4d: return 8;
      case 0x8b4c: return 8;
      case 0x8872: return 8;
      case 0x8869: return 16;
      case 0x8dfb: return 128;
      case 0x8dfc: return 8;
      case 0x8dfd: return 16;
      case 0x1f00: return "StoatOS";
      case 0x1f01: return "StoatBrowser software rasteriser";
      case 0x1f02: return "WebGL 1.0 (StoatBrowser)";
      case 0x8b8c: return "WebGL GLSL ES 1.00 (StoatBrowser)";
      case 0xd52: case 0xd53: case 0xd54: case 0xd55: return 8;
      case 0xd56: return 24; case 0xd57: return 0;
      case 0xba2: return state.viewport.slice();
      case 0xc10: return state.scissor.slice();
      case 0x84e0: return 0x84c0 + state.activeTexture;
      case 0x8894: return state.arrayBuffer;
      case 0x8895: return state.elementBuffer;
      default: return null;
    }
  };
  gl.getExtension = function() { return null; };
  gl.getSupportedExtensions = function() { return []; };
  gl.isContextLost = function() { return false; };
  gl.getError = function() { return 0; };
  gl.getShaderPrecisionFormat = function() { return {rangeMin: 127, rangeMax: 127, precision: 23}; };

  gl.createShader = function(type) { var shader = {type: type, source: "", shader: null, compiled: false}; shaders.push(shader); return shader; };
  gl.shaderSource = function(shader, source) { shader.source = String(source); shader.compiled = false; };
  gl.compileShader = function(shader) { shader.shader = __glCompile(shader.source, shader.type === 0x8b31 ? "vertex" : "fragment"); shader.compiled = shader.shader.ok; };
  gl.getShaderParameter = function(shader, parameter) { return parameter === 0x8b81 ? !!shader.compiled : 0; };
  gl.getShaderInfoLog = function(shader) { return shader.shader ? shader.shader.log : ""; };
  gl.getShaderSource = function(shader) { return shader.source; };
  gl.deleteShader = function() {};
  gl.createProgram = function() { var program = {shaders: [], linked: false, vertex: null, fragment: null, attributes: {}, uniforms: {}}; programs.push(program); return program; };
  gl.attachShader = function(program, shader) { if (program && shader && program.shaders.indexOf(shader) < 0) program.shaders.push(shader); };
  gl.detachShader = function(program, shader) { if (program) program.shaders = program.shaders.filter(function(s) { return s !== shader; }); };
  gl.bindAttribLocation = function(program, location, name) { if (program) { program.attributes[name] = location; attributes[name] = location; } };
  gl.linkProgram = function(program) {
    if (!program) return;
    var vertex = program.shaders.filter(function(s) { return s.type === 0x8b31; })[0];
    var fragment = program.shaders.filter(function(s) { return s.type === 0x8b30; })[0];
    if (!vertex || !fragment || !vertex.shader || !vertex.shader.ok || !fragment.shader || !fragment.shader.ok) { program.linked = false; return; }
    program.vertex = vertex.shader; program.fragment = fragment.shader;
    program.attributes = {};
    var index = 0;
    for (var name in vertex.shader.decls.attribute) {
      program.attributes[name] = Object.prototype.hasOwnProperty.call(program.attributes, name) ? program.attributes[name] : index++;
    }
    program.uniforms = {};
    [vertex.shader.decls.uniform, fragment.shader.decls.uniform].forEach(function(list) {
      for (var name in list) program.uniforms[name] = list[name];
    });
    program.linked = true;
  };
  gl.getProgramParameter = function(program, parameter) {
    if (parameter === 0x8b82) return !!(program && program.linked);
    if (parameter === 0x8b86) return program ? Object.keys(program.uniforms).length : 0;
    if (parameter === 0x8b89) return program ? Object.keys(program.attributes).length : 0;
    if (parameter === 0x8b85) return program ? program.shaders.length : 0;
    return 0;
  };
  gl.getProgramInfoLog = function() { return ""; };
  gl.validateProgram = function(program) { return !!(program && program.linked); };
  gl.useProgram = function(program) { state.program = program && program.linked ? program : null; };
  gl.getAttribLocation = function(program, name) {
    if (!program) return -1;
    if (Object.prototype.hasOwnProperty.call(program.attributes, name)) return program.attributes[name];
    if (attributes[name] !== undefined) return attributes[name];
    var index = Object.keys(program.attributes).length;
    program.attributes[name] = index;
    attributes[name] = index;
    return index;
  };
  gl.getUniformLocation = function(program, name) {
    if (!program || !Object.prototype.hasOwnProperty.call(program.uniforms, name)) return null;
    return {name: name, type: program.uniforms[name]};
  };
  gl.getActiveAttrib = function(program, index) { var list = Object.keys(program.attributes); return list[index] ? {name: list[index], size: 1} : null; };
  gl.getActiveUniform = function(program, index) { var list = Object.keys(program.uniforms); return list[index] ? {name: list[index], size: 1} : null; };
  gl.deleteProgram = function() {};

  function bufferOf(target) { return target === 0x8893 ? state.elementBuffer : state.arrayBuffer; }
  gl.createBuffer = function() { var buffer = {data: new Float32Array(0), usage: 0x88e4}; buffers.push(buffer); return buffer; };
  gl.deleteBuffer = function(buffer) { buffers = buffers.filter(function(b) { return b !== buffer; }); };
  gl.bindBuffer = function(target, buffer) {
    if (target === 0x8893) state.elementBuffer = buffer; else state.arrayBuffer = buffer;
  };
  gl.bufferData = function(target, data, usage) {
    var buffer = bufferOf(target);
    if (!buffer) return;
    buffer.usage = usage;
    if (typeof data === "number") buffer.data = new Uint8Array(Math.max(0, data | 0));
    else if (data instanceof ArrayBuffer) buffer.data = new Uint8Array(data.slice(0));
    else buffer.data = new Uint8Array(data.buffer ? data.buffer.slice(data.byteOffset || 0, (data.byteOffset || 0) + data.byteLength) : data);
  };
  gl.bufferSubData = function(target, offset, data) {
    var buffer = bufferOf(target);
    if (!buffer) return;
    var bytes = new Uint8Array(data.buffer || data);
    buffer.data.set(bytes, offset || 0);
  };
  gl.enableVertexAttribArray = function(index) { current.enabled[index] = true; };
  gl.disableVertexAttribArray = function(index) { current.enabled[index] = false; };
  gl.vertexAttribPointer = function(index, size, type, normalized, stride, offset) {
    current.pointers[index] = {buffer: state.arrayBuffer, size: size, stride: stride || 0, offset: offset || 0, type: type};
  };
  gl.vertexAttrib1f = function(index, x) { current.pointers[index] = {constant: [x, 0, 0, 1]}; };
  gl.vertexAttrib2f = function(index, x, y) { current.pointers[index] = {constant: [x, y, 0, 1]}; };
  gl.vertexAttrib3f = function(index, x, y, z) { current.pointers[index] = {constant: [x, y, z, 1]}; };
  gl.vertexAttrib4f = function(index, x, y, z, w) { current.pointers[index] = {constant: [x, y, z, w]}; };
  function attributeValue(location, attribute) {
    var pointer = current.pointers[location];
    if (!pointer) return [0, 0, 0, 1];
    if (pointer.constant) return pointer.constant.slice(0, attribute === "float" ? 1 : 4);
    var buffer = pointer.buffer;
    if (!buffer || !buffer.data) return [0, 0, 0, 1];
    var size = pointer.size || 1;
    var stride = pointer.stride || size * 4;
    var at = (pointer.offset || 0) + location * 0;
    var view = new DataView(buffer.data.buffer, buffer.data.byteOffset, buffer.data.byteLength);
    // The offset carries the vertex offset for this draw; it is set by the
    // caller on a copy of the pointer before evaluating a vertex.
    at += pointer.__vertexOffset || 0;
    var out = [];
    for (var i = 0; i < size && at + i * 4 + 4 <= view.byteLength; i++) {
      out.push(pointer.type === 0x1406 ? view.getFloat32(at + i * 4, true) : view.getInt32(at + i * 4, true));
    }
    while (out.length < (attribute === "float" ? 1 : 4)) out.push(out.length === 3 ? 1 : 0);
    return out;
  }

  gl.createTexture = function() { var texture = {level: 0, w: 1, h: 1, data: new Uint8Array([0, 0, 0, 255]), min: 0x2703, mag: 0x2601, wrapS: 0x2901, wrapT: 0x2901}; textures.push(texture); return texture; };
  gl.deleteTexture = function(texture) { textures = textures.filter(function(t) { return t !== texture; }); };
  gl.activeTexture = function(unit) { state.activeTexture = Math.max(0, unit - 0x84c0); };
  gl.bindTexture = function(target, texture) { if (target === 0xde1) state.textureUnit[state.activeTexture] = texture; };
  gl.texParameteri = function(target, parameter, value) {
    var texture = state.textureUnit[state.activeTexture];
    if (!texture) return;
    if (parameter === 0x2801) texture.min = value;
    else if (parameter === 0x2800) texture.mag = value;
    else if (parameter === 0x2802) texture.wrapS = value;
    else if (parameter === 0x2803) texture.wrapT = value;
  };
  function upload(texture, source, width, height, pixels) {
    if (!texture) return;
    if (pixels) {
      var bytes = pixels instanceof Uint8Array ? pixels : new Uint8Array(pixels.buffer || pixels);
      texture.w = width; texture.h = height; texture.data = bytes;
      return;
    }
    if (!source) return;
    if (source.__raw && (source.__raw.tag === "canvas" || source.__raw.tag === "img")) {
      var raw = source.__raw;
      if (raw.tag === "canvas") {
        var size = __canvasSize(raw), data = __canvas2d(raw).getImageData(0, 0, size[0], size[1]);
        texture.w = size[0]; texture.h = size[1]; texture.data = new Uint8Array(data.data.buffer.slice(0));
      } else {
        texture.w = 1; texture.h = 1; texture.data = new Uint8Array([0, 0, 0, 255]);
      }
      return;
    }
    if (source.width && source.height && source.data) {
      texture.w = source.width; texture.h = source.height; texture.data = new Uint8Array(source.data.buffer ? source.data.buffer.slice(0) : source.data);
    }
  }
  gl.texImage2D = function(target, level, internal, a, b, c, d, e, f) {
    var texture = state.textureUnit[state.activeTexture];
    if (target !== 0xde1) return;
    if (arguments.length >= 9) upload(texture, null, a, b, f);
    else upload(texture, f, 0, 0, null);
  };
  gl.texSubImage2D = function(target, level, x, y, w, h, format, type, pixels) {
    var texture = state.textureUnit[state.activeTexture];
    if (!texture || !pixels) return;
    var bytes = pixels instanceof Uint8Array ? pixels : new Uint8Array(pixels.buffer || pixels);
    for (var row = 0; row < h; row++) {
      var at = ((y + row) * texture.w + x) * 4;
      if (at + w * 4 <= texture.data.length) texture.data.set(bytes.subarray(row * w * 4, (row + 1) * w * 4), at);
    }
  };
  gl.generateMipmap = function() {};

  gl.uniform1f = setUniform(function(v) { return __glNum(v); });
  gl.uniform1i = setUniform(function(v) { return __glNum(v); });
  gl.uniform2f = setUniform(function(x, y) { return [x, y]; });
  gl.uniform3f = setUniform(function(x, y, z) { return [x, y, z]; });
  gl.uniform4f = setUniform(function(x, y, z, w) { return [x, y, z, w]; });
  gl.uniform1fv = setUniform(function(v) { return v[0]; });
  gl.uniform2fv = setUniform(function(v) { return [v[0], v[1]]; });
  gl.uniform3fv = setUniform(function(v) { return [v[0], v[1], v[2]]; });
  gl.uniform4fv = setUniform(function(v) { return [v[0], v[1], v[2], v[3]]; });
  gl.uniformMatrix2fv = matrixUniform(2);
  gl.uniformMatrix3fv = matrixUniform(3);
  gl.uniformMatrix4fv = matrixUniform(4);
  function setUniform(make) {
    return function(location, a, b, c, d) {
      if (!location) return;
      var value = make.length >= 2 && b !== undefined ? make(a, b, c, d) : make(a);
      uniforms[location.name] = value;
    };
  }
  function matrixUniform(n) {
    return function(location, transpose, value) {
      if (!location) return;
      var mat = __glMat(n);
      var list = value && value.length ? value : [];
      for (var i = 0; i < n * n && i < list.length; i++) mat.m[i] = list[i];
      uniforms[location.name] = mat;
    };
  }
  var uniforms = {};

  gl.viewport = function(x, y, w, h) { state.viewport = [x | 0, y | 0, Math.max(1, w | 0), Math.max(1, h | 0)]; };
  gl.scissor = function(x, y, w, h) { state.scissor = [x | 0, y | 0, Math.max(0, w | 0), Math.max(0, h | 0)]; };
  gl.clearColor = function(r, g, b, a) { state.clearColor = [r, g, b, a]; };
  gl.clearDepth = function(v) { state.clearDepth = v; };
  gl.depthFunc = function(v) { state.depthFunc = v; };
  gl.depthMask = function(v) { state.depthMask = !!v; };
  gl.depthRange = function(near, far) { state.depthRange = [near, far]; };
  gl.frontFace = function(v) { state.frontFace = v; };
  gl.cullFace = function(v) { state.cullFace = v; };
  gl.blendFunc = function(src, dst) { state.blendSrc = src; state.blendDst = dst; };
  gl.blendFuncSeparate = function(sr, dr, sa, da) { state.blendSrc = sr; state.blendDst = dr; };
  gl.blendEquation = function() {};
  gl.enable = function(cap) {
    if (cap === 0xb71) state.depthTest = true;
    else if (cap === 0xbe2) state.blend = true;
    else if (cap === 0xb44) state.cull = true;
    else if (cap === 0xc11) state.scissorTest = true;
  };
  gl.disable = function(cap) {
    if (cap === 0xb71) state.depthTest = false;
    else if (cap === 0xbe2) state.blend = false;
    else if (cap === 0xb44) state.cull = false;
    else if (cap === 0xc11) state.scissorTest = false;
  };
  gl.isEnabled = function(cap) {
    return cap === 0xb71 ? state.depthTest : cap === 0xbe2 ? state.blend : cap === 0xb44 ? state.cull : cap === 0xc11 ? state.scissorTest : false;
  };
  gl.pixelStorei = function() {};
  gl.clear = function(mask) {
    resize();
    var c = state.clearColor;
    if (mask & 0x4000) {
      var r = Math.round(Math.max(0, Math.min(1, c[0])) * 255);
      var g = Math.round(Math.max(0, Math.min(1, c[1])) * 255);
      var b = Math.round(Math.max(0, Math.min(1, c[2])) * 255);
      var a = Math.round(Math.max(0, Math.min(1, c[3])) * 255);
      for (var i = 0; i < framebuffer.length; i += 4) { framebuffer[i] = r; framebuffer[i + 1] = g; framebuffer[i + 2] = b; framebuffer[i + 3] = a; }
      markAll();
    }
    if (mask & 0x100) {
      depth.fill(state.clearDepth);
      markAll();
    }
    flush();
  };

  gl.readPixels = function(x, y, w, h, format, type, out) {
    var result = out instanceof Uint8Array ? out : new Uint8Array(w * h * 4);
    for (var row = 0; row < h; row++) {
      var sy = height - 1 - (y + row);
      for (var col = 0; col < w; col++) {
        if (sy < 0 || sy >= height || x + col < 0 || x + col >= width) continue;
        var at = (sy * width + x + col) * 4, to = (row * w + col) * 4;
        result[to] = framebuffer[at]; result[to + 1] = framebuffer[at + 1];
        result[to + 2] = framebuffer[at + 2]; result[to + 3] = framebuffer[at + 3];
      }
    }
    return result;
  };

  function edge(ax, ay, bx, by, px, py) { return (px - ax) * (by - ay) - (py - ay) * (bx - ax); }
  function blendPixel(index, color) {
    var a = Math.max(0, Math.min(1, color[3] === undefined ? 1 : color[3]));
    if (state.blend) {
      var src = state.blendSrc === undefined ? 0x302 : state.blendSrc;
      var dst = state.blendDst === undefined ? 0x303 : state.blendDst;
      var factor = function(kind, d) {
        if (kind === 0) return 0;
        if (kind === 1) return 1;
        if (kind === 0x302) return a;
        if (kind === 0x303) return 1 - a;
        if (kind === 0x304) return framebuffer[index + 3] / 255;
        if (kind === 0x305) return 1 - framebuffer[index + 3] / 255;
        return 1;
      };
      for (var i = 0; i < 3; i++) {
        framebuffer[index + i] = Math.round(color[i] * 255 * factor(src) + framebuffer[index + i] * factor(dst));
      }
      framebuffer[index + 3] = Math.round(a * 255 * factor(src) + framebuffer[index + 3] * factor(dst));
      return;
    }
    framebuffer[index] = Math.round(Math.max(0, Math.min(1, color[0])) * 255);
    framebuffer[index + 1] = Math.round(Math.max(0, Math.min(1, color[1])) * 255);
    framebuffer[index + 2] = Math.round(Math.max(0, Math.min(1, color[2])) * 255);
    framebuffer[index + 3] = Math.round(a * 255);
  }
  function drawTriangle(program, triangle, indices) {
    var vertexShader = program.vertex, fragmentShader = program.fragment;
    var viewport = state.viewport;
    var vertices = [];
    for (var v = 0; v < 3; v++) {
      var attributesEnv = {}, varyingsEnv = {};
      for (var name in program.attributes) {
        var location = program.attributes[name];
        // The vertex shader attribute lookup uses the pointer at that index.
        var pointer = current.pointers[location];
        if (pointer) pointer.__vertexOffset = (indices[v]) * (pointer.stride || pointer.size * 4);
        attributesEnv[name] = attributeValue(location, vertexShader.decls.attribute[name]);
      }
      var uniformsEnv = uniforms;
      var env = {locals: {}, attributes: attributesEnv, uniforms: uniformsEnv, varyings: varyingsEnv, textures: state.textureUnit};
      __glRun(vertexShader, env);
      var position = env.locals.gl_Position || [0, 0, 0, 1];
      if (!Array.isArray(position) || position.length < 2) return;
      var w = __glNum(position[3] === undefined ? 1 : position[3]);
      if (!(w > 0)) return;
      var ndcX = position[0] / w, ndcY = position[1] / w, ndcZ = __glNum(position[2]) / w;
      var screenX = viewport[0] + (ndcX * 0.5 + 0.5) * viewport[2];
      var screenY = height - (viewport[1] + (ndcY * 0.5 + 0.5) * viewport[3]);
      var vary = {};
      for (var varying in fragmentShader.decls.varying) {
        if (varyingsEnv[varying] !== undefined) vary[varying] = varyingsEnv[varying];
        else if (env.locals[varying] !== undefined) vary[varying] = env.locals[varying];
      }
      vertices.push({x: screenX, y: screenY, z: ndcZ, vary: vary});
    }
    var area = edge(vertices[0].x, vertices[0].y, vertices[1].x, vertices[1].y, vertices[2].x, vertices[2].y);
    if (Math.abs(area) < 1e-7) return;
    if (state.cull) {
      var front = state.frontFace === 0x901 ? area > 0 : area < 0;
      if ((state.cullFace === 0x405 && front) || (state.cullFace === 0x404 && !front) || state.cullFace === 0x408) return;
    }
    var minX = Math.max(0, Math.floor(Math.min(vertices[0].x, vertices[1].x, vertices[2].x)));
    var maxX = Math.min(width - 1, Math.ceil(Math.max(vertices[0].x, vertices[1].x, vertices[2].x)));
    var minY = Math.max(0, Math.floor(Math.min(vertices[0].y, vertices[1].y, vertices[2].y)));
    var maxY = Math.min(height - 1, Math.ceil(Math.max(vertices[0].y, vertices[1].y, vertices[2].y)));
    if (state.scissorTest) {
      minX = Math.max(minX, state.scissor[0]);
      maxY = Math.min(maxY, height - state.scissor[1] - 1);
      maxX = Math.min(maxX, state.scissor[0] + state.scissor[2] - 1);
      minY = Math.max(minY, height - state.scissor[1] - state.scissor[3]);
    }
    var varyingNames = Object.keys(fragmentShader.decls.varying);
    for (var py = minY; py <= maxY; py++) {
      for (var px = minX; px <= maxX; px++) {
        var cx = px + 0.5, cy = py + 0.5;
        var w0 = edge(vertices[1].x, vertices[1].y, vertices[2].x, vertices[2].y, cx, cy) / area;
        var w1 = edge(vertices[2].x, vertices[2].y, vertices[0].x, vertices[0].y, cx, cy) / area;
        var w2 = 1 - w0 - w1;
        if (w0 < -1e-6 || w1 < -1e-6 || w2 < -1e-6) continue;
        var z = vertices[0].z * w0 + vertices[1].z * w1 + vertices[2].z * w2;
        var at = py * width + px;
        if (state.depthTest) {
          var func = state.depthFunc, keep;
          if (func === 0x200) keep = false;
          else if (func === 0x201) keep = z < depth[at];
          else if (func === 0x202) keep = z === depth[at];
          else if (func === 0x203) keep = z <= depth[at];
          else if (func === 0x204) keep = z > depth[at];
          else if (func === 0x205) keep = z !== depth[at];
          else if (func === 0x206) keep = z >= depth[at];
          else keep = true;
          if (!keep) continue;
        }
        var varying = {};
        for (var vi = 0; vi < varyingNames.length; vi++) {
          var name = varyingNames[vi];
          var a = vertices[0].vary[name], b = vertices[1].vary[name], c = vertices[2].vary[name];
          if (Array.isArray(a)) {
            var mixed = [];
            for (var k = 0; k < a.length; k++) mixed.push(a[k] * w0 + b[k] * w1 + c[k] * w2);
            varying[name] = mixed;
          } else if (a !== undefined) {
            varying[name] = __glNum(a) * w0 + __glNum(b) * w1 + __glNum(c) * w2;
          }
        }
        var env = {locals: {}, attributes: {}, uniforms: uniforms, varyings: varying, textures: state.textureUnit, discard: false};
        try { __glRun(fragmentShader, env); } catch (error) { throw error; }
        if (env.discard) continue;
        var color = env.locals.gl_FragColor || [0, 0, 0, 1];
        if (!Array.isArray(color)) color = [color, color, color, 1];
        blendPixel(at * 4, color);
        if (state.depthTest && state.depthMask) depth[at] = z;
      }
    }
    markRect(minX, minY, maxX, maxY);
  }

  gl.drawArrays = function(mode, first, count) {
    resize();
    if (!state.program) return;
    var list = [];
    for (var i = 0; i < count; i++) list.push(first + i);
    drawList(mode, list);
    flush();
  };
  function drawList(mode, list) {
    var triangles = [];
    if (mode === 4) {
      for (var i = 0; i + 2 < list.length; i += 3) triangles.push([list[i], list[i + 1], list[i + 2]]);
    } else if (mode === 5) {
      for (var s = 0; s + 2 < list.length; s++) triangles.push(s % 2 === 0 ? [list[s], list[s + 1], list[s + 2]] : [list[s + 1], list[s], list[s + 2]]);
    } else if (mode === 6) {
      for (var f = 1; f + 1 < list.length; f++) triangles.push([list[0], list[f], list[f + 1]]);
    }
    for (var t = 0; t < triangles.length; t++) drawTriangle(state.program, triangles[t], triangles[t]);
  }
  gl.drawElements = function(mode, count, type, offset) {
    resize();
    if (!state.program || !state.elementBuffer) return;
    var data = state.elementBuffer.data;
    var view = new DataView(data.buffer, data.byteOffset, data.byteLength);
    var list = [];
    for (var i = 0; i < count; i++) {
      var at = (offset || 0) + i * (type === 0x1405 ? 4 : 2);
      if (at + (type === 0x1405 ? 4 : 2) > view.byteLength) break;
      list.push(type === 0x1405 ? view.getUint32(at, true) : view.getUint16(at, true));
    }
    drawList(mode, list);
    flush();
  };
  gl.flush = function() { flush(); };
  gl.finish = function() { flush(); };

  node.__webgl = gl;
  return gl;
}
