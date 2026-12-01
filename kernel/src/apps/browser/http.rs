//! HTTP/1.1 messages: request building and response parsing (content length,
//! chunked transfer, redirects, cookies, content coding and the caching rules
//! the browser implements). No I/O happens here.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::url::Url;

/// Largest response the browser accepts, before and after decompression.
pub const MAX_RESPONSE: usize = 8 * 1024 * 1024;
/// Header block and count bounds: a hostile server must not be able to turn a
/// small response into millions of allocated header strings.
const MAX_HEAD: usize = 64 * 1024;
const MAX_HEADERS: usize = 256;
const USER_AGENT: &str = "Mozilla/5.0 (StoatOS; x86_64) StoatBrowser/1.0";

/// Request-side cache validators for a conditional GET.
#[derive(Clone, Copy, Debug, Default)]
pub struct Validators<'a> {
    pub etag: Option<&'a str>,
    pub last_modified: Option<&'a str>,
}

/// Header values may contain visible text and horizontal tabs, but never a
/// line break: cookies are later pasted into request headers verbatim.
fn header_value_ok(value: &str) -> bool {
    !value.bytes().any(|b| b.is_ascii_control() && b != b'\t')
}

/// Cookie names and domains become part of `name=value` request text, so they
/// must not contain separators or controls. Values may contain `=` (base64
/// padding is normal) but not `;` or controls.
fn cookie_name_ok(text: &str) -> bool {
    !text.is_empty() && !text.bytes().any(|b| b.is_ascii_control() || matches!(b, b';' | b'='))
}

fn cookie_value_ok(text: &str) -> bool {
    !text.bytes().any(|b| b.is_ascii_control() || b == b';')
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// HTTP version as (major, minor). Keep-alive defaults differ by version.
    pub version: (u8, u8),
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    pub fn set_cookies(&self) -> impl Iterator<Item = &str> {
        self.headers.iter().filter(|(key, _)| key.eq_ignore_ascii_case("set-cookie")).map(|(_, value)| value.as_str())
    }

    pub fn is_redirect(&self) -> bool {
        matches!(self.status, 301 | 302 | 303 | 307 | 308) && self.header("location").is_some()
    }

    /// Whether the connection can carry another request after this response.
    ///
    /// A body without a length or chunked framing ends at connection close, so
    /// that response can never be followed by another on the same socket.
    pub fn keep_alive(&self) -> bool {
        let connection = self.header("connection").map(|value| value.to_ascii_lowercase());
        if connection.as_deref().is_some_and(|value| value.split(',').any(|token| token.trim() == "close")) {
            return false;
        }
        let framed = self.status / 100 == 1
            || self.status == 204
            || self.status == 304
            || self.header("content-length").is_some()
            || self.header("transfer-encoding").is_some();
        framed
            && (self.version >= (1, 1)
                || connection.as_deref().is_some_and(|value| value.split(',').any(|token| token.trim() == "keep-alive")))
    }
}

/// The framing of a response body. `Close` means the body ends when the peer
/// closes the connection; `None` marks a response that cannot carry a body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    ContentLength(usize),
    Chunked,
    Close,
    None,
}

/// The response head, available before the body has finished arriving. The
/// streaming fetch path parses this once and then emits body bytes as they are
/// decoded, instead of buffering the whole response first.
#[derive(Clone, Debug)]
pub struct ResponseHead {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub version: (u8, u8),
    /// Byte offset of the first body byte in the buffer that was parsed.
    pub body_start: usize,
}

impl ResponseHead {
    pub fn header(&self, name: &str) -> Option<&str> {
        header_of(&self.headers, name)
    }

    pub fn set_cookies(&self) -> impl Iterator<Item = &str> {
        self.headers.iter().filter(|(key, _)| key.eq_ignore_ascii_case("set-cookie")).map(|(_, value)| value.as_str())
    }

    pub fn framing(&self) -> Framing {
        if self.status / 100 == 1 || self.status == 204 || self.status == 304 {
            return Framing::None;
        }
        if self.header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
            return Framing::Chunked;
        }
        if let Some(length) = self.header("content-length").and_then(|v| v.parse::<usize>().ok()) {
            return Framing::ContentLength(length);
        }
        Framing::Close
    }

    /// Whether the connection may carry another request after this response.
    pub fn keep_alive(&self) -> bool {
        let connection = self.header("connection").map(|value| value.to_ascii_lowercase());
        if connection.as_deref().is_some_and(|value| value.split(',').any(|token| token.trim() == "close")) {
            return false;
        }
        !matches!(self.framing(), Framing::Close | Framing::None)
            && (self.version >= (1, 1)
                || connection.as_deref().is_some_and(|value| value.split(',').any(|token| token.trim() == "keep-alive")))
    }
}

/// Parses only the response head. `Ok(None)` means the header block is not
/// complete yet. The returned offset lets a streaming caller skip the head and
/// decode body framing incrementally.
pub fn parse_response_head(raw: &[u8]) -> Result<Option<ResponseHead>, &'static str> {
    let Some(head_end) = find(raw, b"\r\n\r\n", 0) else {
        return Ok(None);
    };
    if head_end > MAX_HEAD {
        return Err("the response headers are too large");
    }
    let head = core::str::from_utf8(&raw[..head_end]).map_err(|_| "the response headers are not text")?;
    let (status, version, headers) = parse_head(head).ok_or("the server did not answer with HTTP")?;
    Ok(Some(ResponseHead { status, headers, version, body_start: head_end + 4 }))
}

/// Builds a request. `body` is `Some((content_type, bytes))` for POST.
/// Conditional headers are only sent for GET requests.
pub fn build_request(url: &Url, cookies: &str, body: Option<(&str, &[u8])>, validators: Validators<'_>, origin: Option<&str>) -> Vec<u8> {
    let method = if body.is_some() { "POST" } else { "GET" };
    let mut text = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {USER_AGENT}\r\nAccept: text/html,text/plain,*/*;q=0.8\r\nAccept-Encoding: {ACCEPT_ENCODING}\r\nConnection: keep-alive\r\n",
        url.path,
        url.host_header()
    );
    if let Some(origin) = origin.filter(|value| !value.is_empty() && header_value_ok(value)) {
        text.push_str(&format!("Origin: {origin}\r\n"));
    }
    if !cookies.is_empty() {
        text.push_str(&format!("Cookie: {cookies}\r\n"));
    }
    if body.is_none() {
        if let Some(etag) = validators.etag.filter(|v| header_value_ok(v)) {
            text.push_str(&format!("If-None-Match: {etag}\r\n"));
        }
        if let Some(modified) = validators.last_modified.filter(|v| header_value_ok(v)) {
            text.push_str(&format!("If-Modified-Since: {modified}\r\n"));
        }
    }
    if let Some((content_type, bytes)) = body {
        text.push_str(&format!("Content-Type: {content_type}\r\nContent-Length: {}\r\n", bytes.len()));
    }
    text.push_str("\r\n");
    let mut out = text.into_bytes();
    if let Some((_, bytes)) = body {
        out.extend_from_slice(bytes);
    }
    out
}

/// Whether `method` is an HTTP token the request line can carry. A page
/// controls `init.method`, so a value containing CR/LF or a space would split
/// the browser's own request into a smuggled second message; only RFC 9110
/// method characters of a sane length are accepted.
pub fn method_ok(method: &str) -> bool {
    !method.is_empty()
        && method.len() <= 32
        && method.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~')
        })
}

/// Request headers a page may not set. The browser owns these so a script
/// cannot forge its own origin, inject cookies, rewrite the host or smuggle a
/// framing header past the request builder.
pub fn header_allowed_from_script(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.is_empty() || lower.bytes().any(|b| !b.is_ascii_graphic() || b == b':') {
        return false;
    }
    if lower.starts_with("proxy-") || lower.starts_with("sec-") || lower.starts_with("access-control-") {
        return false;
    }
    !matches!(
        lower.as_str(),
        "accept-charset"
            | "accept-encoding"
            | "connection"
            | "content-length"
            | "cookie"
            | "cookie2"
            | "date"
            | "expect"
            | "host"
            | "keep-alive"
            | "origin"
            | "referer"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "user-agent"
            | "via"
    )
}

/// Builds the CORS preflight for `method` and `names`. The preflight carries no
/// cookies and no body: it asks the server whether the real request would be
/// allowed, and the browser sends the real request only after it answers yes.
pub fn build_preflight_request(url: &Url, origin: &str, method: &str, names: &[String]) -> Vec<u8> {
    let method = if method_ok(method) { method } else { "GET" };
    let mut text = format!(
        "OPTIONS {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {USER_AGENT}\r\nAccept: */*\r\nAccept-Encoding: identity\r\nConnection: close\r\nOrigin: {}\r\nAccess-Control-Request-Method: {method}\r\n",
        url.path,
        url.host_header(),
        origin.trim()
    );
    if !names.is_empty() {
        text.push_str(&format!("Access-Control-Request-Headers: {}\r\n", names.join(", ")));
    }
    text.push_str("\r\n");
    text.into_bytes()
}

/// Builds a script-originated fetch/XHR request. Scripts ask for `identity` so
/// the streaming decoder can deliver body bytes before the response ends; the
/// page fetch path still negotiates compression for HTML and CSS. `origin` is
/// the browser-computed document origin; a script-supplied `Origin` header is
/// discarded by [`header_allowed_from_script`].
pub fn build_fetch_request(
    url: &Url,
    cookies: &str,
    method: &str,
    extra: &[(String, String)],
    body: Option<&[u8]>,
    origin: Option<&str>,
) -> Vec<u8> {
    let method = if method_ok(method) { method } else { "GET" };
    let mut text = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {USER_AGENT}\r\nAccept: */*\r\nAccept-Encoding: identity\r\nConnection: keep-alive\r\n",
        url.path,
        url.host_header()
    );
    if let Some(origin) = origin.filter(|value| !value.is_empty() && header_value_ok(value)) {
        text.push_str(&format!("Origin: {origin}\r\n"));
    }
    if !cookies.is_empty() {
        text.push_str(&format!("Cookie: {cookies}\r\n"));
    }
    for (name, value) in extra {
        if header_allowed_from_script(name) && header_value_ok(value) {
            text.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    if let Some(bytes) = body {
        if !extra.iter().any(|(name, _)| name.eq_ignore_ascii_case("content-type")) {
            text.push_str("Content-Type: application/x-www-form-urlencoded\r\n");
        }
        text.push_str(&format!("Content-Length: {}\r\n", bytes.len()));
    }
    text.push_str("\r\n");
    let mut out = text.into_bytes();
    if let Some(bytes) = body {
        out.extend_from_slice(bytes);
    }
    out
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() || from > haystack.len() - needle.len() {
        return None;
    }
    (from..=haystack.len() - needle.len()).find(|&i| &haystack[i..i + needle.len()] == needle)
}

fn parse_head(head: &str) -> Option<(u16, (u8, u8), Vec<(String, String)>)> {
    let mut lines = head.split("\r\n");
    let status_line = lines.next()?;
    let mut parts = status_line.split(' ');
    let version = parts.next()?.strip_prefix("HTTP/")?;
    let (major, minor) = version.split_once('.')?;
    let version = (major.parse().ok()?, minor.parse().ok()?);
    let status: u16 = parts.next()?.parse().ok()?;
    let mut headers = Vec::new();
    for line in lines {
        if headers.len() >= MAX_HEADERS {
            break;
        }
        let Some((key, value)) = line.split_once(':') else { continue };
        let (key, value) = (key.trim(), value.trim());
        // A bare CR/LF inside a header line is not a line break to this parser,
        // so without this check it would survive into a stored cookie and then
        // be emitted as part of a later `Cookie:` request header.
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic() && b != b':') || !header_value_ok(value) {
            continue;
        }
        headers.push((String::from(key), String::from(value)));
    }
    Some((status, version, headers))
}

fn header_of<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
}

/// Walks chunked framing without copying the body. `Ok(Some(end))` is the byte
/// offset just past the terminal chunk and its trailers; `Ok(None)` means more
/// bytes are needed; `Err` means the framing can never become valid.
///
/// The old decoder rebuilt the whole body on every network read, so an 8 MiB
/// chunked response was decoded thousands of times (quadratic work). Only the
/// final decode now allocates.
fn chunked_end(body: &[u8]) -> Result<Option<usize>, ()> {
    let mut at = 0usize;
    loop {
        let Some(line_end) = find(body, b"\r\n", at) else { return Ok(None) };
        let Ok(size_text) = core::str::from_utf8(&body[at..line_end]) else { return Err(()) };
        let Some(size_text) = size_text.split(';').next() else { return Err(()) };
        let Ok(size) = usize::from_str_radix(size_text.trim(), 16) else { return Err(()) };
        at = line_end + 2;
        if size == 0 {
            // Trailers, terminated by an empty line.
            loop {
                let Some(end) = find(body, b"\r\n", at) else { return Ok(None) };
                let empty = end == at;
                at = end + 2;
                if empty {
                    return Ok(Some(at));
                }
            }
        }
        let Some(end) = at.checked_add(size).and_then(|end| end.checked_add(2)) else { return Err(()) };
        if end > body.len() {
            return Ok(None);
        }
        if &body[end - 2..end] != b"\r\n" {
            return Err(());
        }
        if end > MAX_RESPONSE + MAX_HEAD {
            return Err(());
        }
        at = end;
    }
}

/// Decodes a chunked body that [`chunked_end`] has proved complete.
fn decode_chunked(body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    loop {
        let line_end = find(body, b"\r\n", at)?;
        let size_text = core::str::from_utf8(&body[at..line_end]).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        at = line_end + 2;
        if size == 0 {
            return Some(out);
        }
        let end = at.checked_add(size).and_then(|end| end.checked_add(2))?;
        let total = out.len().checked_add(size)?;
        if end > body.len() || total > MAX_RESPONSE {
            return None;
        }
        out.try_reserve(size).ok()?;
        out.extend_from_slice(&body[at..at + size]);
        at = end;
    }
}

/// Parses the bytes received so far. `Ok(Some(_))` is a complete response,
/// `Ok(None)` means more data is needed, and `Err` is a response that can
/// never become valid. `closed` says the server has closed the connection,
/// which completes a response that has no length.
pub fn parse_response(raw: &[u8], closed: bool) -> Result<Option<Response>, &'static str> {
    let Some(head_end) = find(raw, b"\r\n\r\n", 0) else {
        return if closed { Err("the server closed the connection before sending a response") } else { Ok(None) };
    };
    if head_end > MAX_HEAD {
        return Err("the response headers are too large");
    }
    let head = core::str::from_utf8(&raw[..head_end]).map_err(|_| "the response headers are not text")?;
    let (status, version, headers) = parse_head(head).ok_or("the server did not answer with HTTP")?;
    let body = &raw[head_end + 4..];
    let no_body = status / 100 == 1 || status == 204 || status == 304;
    let chunked = header_of(&headers, "transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let decoded = if no_body {
        Some(Vec::new())
    } else if chunked {
        match chunked_end(body) {
            Ok(Some(end)) => decode_chunked(&body[..end]),
            Ok(None) if closed => return Err("the response ended in the middle of a chunk"),
            Ok(None) => None,
            Err(()) => return Err("the response chunking is malformed"),
        }
    } else if let Some(length) = header_of(&headers, "content-length").and_then(|v| v.parse::<usize>().ok()) {
        if length > MAX_RESPONSE {
            return Err("the response is too large");
        }
        if body.len() >= length {
            Some(body[..length].to_vec())
        } else if closed {
            return Err("the connection closed before the whole body arrived");
        } else {
            None
        }
    } else if closed {
        if body.len() > MAX_RESPONSE {
            return Err("the response is too large");
        }
        Some(body.to_vec())
    } else {
        None
    };
    Ok(decoded.map(|body| Response { status, headers, body, version }))
}

// ------------------------------------------------------------ content coding

#[cfg(any(feature = "http-compression", test))]
const fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            bit += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

/// Only advertise what this build can decode. The Ring 3 browser enables
/// `http-compression`; the kernel's legacy browser does not, so it requests
/// identity rather than risking an unreadable compressed body.
#[cfg(any(feature = "http-compression", test))]
const ACCEPT_ENCODING: &str = "gzip, deflate";
#[cfg(not(any(feature = "http-compression", test)))]
const ACCEPT_ENCODING: &str = "identity";

#[cfg(any(feature = "http-compression", test))]
static CRC32_TABLE: [u32; 256] = crc32_table();

#[cfg(any(feature = "http-compression", test))]
fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &byte in data {
        c = CRC32_TABLE[((c ^ u32::from(byte)) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

#[cfg(any(feature = "http-compression", test))]
fn gunzip(data: &[u8]) -> Result<Vec<u8>, &'static str> {
    if data.len() < 18 || data[0] != 0x1f || data[1] != 0x8b || data[2] != 8 {
        return Err("the gzip body is malformed");
    }
    let flags = data[3];
    let mut at = 10usize;
    if flags & 0x04 != 0 {
        let extra = data.get(at..at + 2).ok_or("the gzip body is malformed")?;
        at += 2 + usize::from(u16::from_le_bytes([extra[0], extra[1]]));
    }
    if flags & 0x08 != 0 {
        at = data[at..].iter().position(|&b| b == 0).map(|p| at + p + 1).ok_or("the gzip body is malformed")?;
    }
    if flags & 0x10 != 0 {
        at = data[at..].iter().position(|&b| b == 0).map(|p| at + p + 1).ok_or("the gzip body is malformed")?;
    }
    if flags & 0x02 != 0 {
        at += 2;
    }
    if at > data.len() - 8 {
        return Err("the gzip body is malformed");
    }
    let trailer = &data[data.len() - 8..];
    let expected_crc = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    let expected_size = u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
    let out = miniz_oxide::inflate::decompress_to_vec_with_limit(&data[at..data.len() - 8], MAX_RESPONSE)
        .map_err(|_| "the gzip body could not be decompressed")?;
    if out.len() as u32 != expected_size || crc32(&out) != expected_crc {
        return Err("the gzip body failed its checksum");
    }
    Ok(out)
}

#[cfg(any(feature = "http-compression", test))]
fn inflate(data: &[u8]) -> Result<Vec<u8>, &'static str> {
    // HTTP's `deflate` is officially zlib-wrapped but many servers send a raw
    // deflate stream; accept both, choosing by the zlib header check bits.
    let zlib = data.len() >= 2 && data[0] & 0x0f == 8 && (u16::from(data[0]) << 8 | u16::from(data[1])) % 31 == 0;
    let result = if zlib {
        miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(data, MAX_RESPONSE)
    } else {
        miniz_oxide::inflate::decompress_to_vec_with_limit(data, MAX_RESPONSE)
    };
    result.map_err(|_| "the deflate body could not be decompressed")
}

/// Applies a response's `Content-Encoding` to its body. Unknown codings are an
/// error rather than being displayed as binary garbage. The decompressed size
/// is bounded by [`MAX_RESPONSE`], so a compression bomb is rejected.
pub fn decode_body(headers: &[(String, String)], body: Vec<u8>) -> Result<Vec<u8>, &'static str> {
    let Some(encoding) = header_of(headers, "content-encoding") else { return Ok(body) };
    #[cfg(any(feature = "http-compression", test))]
    let mut data = body;
    #[cfg(not(any(feature = "http-compression", test)))]
    let data = body;
    if encoding.trim().eq_ignore_ascii_case("identity") || encoding.trim().is_empty() {
        return Ok(data);
    }
    let codings: Vec<&str> = encoding.split(',').map(str::trim).filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("identity")).collect();
    for coding in codings.iter().rev() {
        if data.is_empty() {
            return Ok(data);
        }
        #[cfg(any(feature = "http-compression", test))]
        {
            if coding.eq_ignore_ascii_case("gzip") || coding.eq_ignore_ascii_case("x-gzip") {
                data = gunzip(&data)?;
                continue;
            }
            if coding.eq_ignore_ascii_case("deflate") {
                data = inflate(&data)?;
                continue;
            }
            return Err("the response uses an unsupported content encoding");
        }
        #[cfg(not(any(feature = "http-compression", test)))]
        {
            let _ = coding;
            return Err("this build cannot decode a compressed response");
        }
    }
    Ok(data)
}

// ------------------------------------------------------------------- caching

/// What may be stored for a response, and for how long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CachePolicy {
    pub store: bool,
    /// Freshness lifetime in seconds. Zero means every use must revalidate.
    pub max_age_s: u64,
    pub has_validator: bool,
}

/// Applies the browser's conservative caching rules. Shared caches, `Vary`
/// beyond the request headers this browser controls, authenticated responses,
/// cookie-bearing requests and `Set-Cookie` responses are not stored.
pub fn cache_policy(response: &Response, request_had_cookies: bool) -> CachePolicy {
    let no_store = CachePolicy { store: false, max_age_s: 0, has_validator: false };
    if response.status != 200 || request_had_cookies {
        return no_store;
    }
    if response.header("set-cookie").is_some() {
        return no_store;
    }
    if let Some(vary) = response.header("vary") {
        if vary.split(',').map(str::trim).any(|name| !name.is_empty() && !name.eq_ignore_ascii_case("accept-encoding")) {
            return no_store;
        }
    }
    let etag = response.header("etag").is_some();
    let last_modified = response.header("last-modified").is_some();
    let has_validator = etag || last_modified;
    let mut max_age = 0u64;
    let mut explicit_ttl = false;
    if let Some(control) = response.header("cache-control") {
        for directive in control.split(',') {
            let directive = directive.trim();
            let lower = directive.to_ascii_lowercase();
            if lower == "no-store" || lower == "private" {
                return no_store;
            }
            if lower == "no-cache" {
                return CachePolicy { store: has_validator, max_age_s: 0, has_validator };
            }
            if let Some(value) = lower.strip_prefix("max-age=") {
                max_age = value.trim().trim_matches('"').parse().unwrap_or(0);
                explicit_ttl = true;
            } else if lower == "immutable" && !explicit_ttl {
                max_age = 365 * 24 * 60 * 60;
                explicit_ttl = true;
            }
        }
    }
    if !explicit_ttl && !has_validator {
        // Without freshness information the entry could never be used, so do
        // not spend memory on it.
        return no_store;
    }
    CachePolicy { store: true, max_age_s: max_age, has_validator }
}

/// One stored cookie. `HttpOnly` cookies are sent on requests but are hidden
/// from `document.cookie`, matching the browser security boundary scripts rely on.
#[derive(Clone, Debug)]
pub struct Cookie {
    pub domain: String,
    pub name: String,
    pub value: String,
    pub http_only: bool,
}

/// A cookie jar scoped by host (no path or expiry logic beyond deletion).
#[derive(Clone, Debug, Default)]
pub struct Cookies {
    entries: Vec<Cookie>,
}

impl Cookies {
    /// Records one `Set-Cookie` header received from `host`.
    pub fn store(&mut self, host: &str, header: &str) {
        let mut parts = header.split(';');
        let Some((name, value)) = parts.next().and_then(|first| first.split_once('=')) else { return };
        let (name, value) = (name.trim(), value.trim());
        if !cookie_name_ok(name) || !cookie_value_ok(value) {
            return;
        }
        let mut domain = String::from(host);
        let mut delete = false;
        let mut http_only = false;
        for attribute in parts {
            let attribute = attribute.trim();
            let lower = attribute.to_ascii_lowercase();
            if let Some(d) = lower.strip_prefix("domain=") {
                let d = d.trim_start_matches('.');
                // A server may only set a cookie for itself or a parent domain.
                if cookie_name_ok(d) && (host == d || host.ends_with(&format!(".{d}"))) {
                    domain = String::from(d);
                }
            } else if lower.starts_with("max-age=") && lower[8..].trim().parse::<i64>().is_ok_and(|age| age <= 0) {
                delete = true;
            } else if lower == "httponly" {
                http_only = true;
            }
        }
        self.entries.retain(|cookie| !(cookie.domain == domain && cookie.name == name));
        if !delete && self.entries.len() < 256 {
            self.entries.push(Cookie { domain, name: String::from(name), value: String::from(value), http_only });
        }
    }

    fn matches(cookie: &Cookie, host: &str) -> bool {
        host == cookie.domain || host.ends_with(&format!(".{}", cookie.domain))
    }

    /// The `Cookie` header value for a request to `host`.
    pub fn header_for(&self, host: &str) -> String {
        let mut out = String::new();
        for cookie in &self.entries {
            if Self::matches(cookie, host) {
                if !out.is_empty() {
                    out.push_str("; ");
                }
                out.push_str(&format!("{}={}", cookie.name, cookie.value));
            }
        }
        out
    }

    /// The value `document.cookie` may expose: `HttpOnly` cookies are omitted.
    pub fn script_header_for(&self, host: &str) -> String {
        let mut out = String::new();
        for cookie in &self.entries {
            if !cookie.http_only && Self::matches(cookie, host) {
                if !out.is_empty() {
                    out.push_str("; ");
                }
                out.push_str(&format!("{}={}", cookie.name, cookie.value));
            }
        }
        out
    }

    pub fn entries(&self) -> &[Cookie] {
        &self.entries
    }

    pub fn load(&mut self, domain: &str, name: &str, value: &str) {
        if self.entries.len() < 256 && cookie_name_ok(domain) && cookie_name_ok(name) && cookie_value_ok(value) {
            self.entries.push(Cookie {
                domain: String::from(domain),
                name: String::from(name),
                value: String::from(value),
                http_only: false,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_length_response() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nSet-Cookie: a=b\r\n\r\nhello world";
        assert_eq!(parse_response(&raw[..30], false), Ok(None));
        let response = parse_response(raw, false).expect("parse").expect("complete");
        assert_eq!((response.status, response.body.as_slice()), (200, &b"hello"[..]));
        assert_eq!(response.set_cookies().collect::<Vec<_>>(), ["a=b"]);
        assert!(response.keep_alive());
    }

    #[test]
    fn chunked_response() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n5;x=1\r\npedia\r\n0\r\n\r\n";
        let response = parse_response(raw, false).expect("parse").expect("complete");
        assert_eq!(response.body, b"Wikipedia");
        assert_eq!(parse_response(&raw[..raw.len() - 4], false), Ok(None));
        assert!(parse_response(&raw[..raw.len() - 4], true).is_err());
        // Chunk data that looks like a terminator must not complete early.
        let tricky = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n0\r\n\r\n\r\n0\r\n\r\n";
        let response = parse_response(tricky, false).expect("parse").expect("complete");
        assert_eq!(response.body, b"0\r\n\r\n");
    }

    #[test]
    fn oversized_chunk_length_is_rejected_without_overflow() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\nx";
        // A chunk larger than the accepted response can never become valid, so
        // it is rejected as soon as its size line is complete.
        assert!(parse_response(raw, false).is_err());
        assert!(parse_response(raw, true).is_err());
    }

    #[test]
    fn body_until_close_and_errors() {
        let raw = b"HTTP/1.0 200 OK\r\n\r\npartial";
        assert_eq!(parse_response(raw, false), Ok(None));
        assert_eq!(parse_response(raw, true).expect("p").expect("c").body, b"partial");
        assert!(parse_response(b"garbage\r\n\r\n", false).is_err());
        assert!(parse_response(b"", true).is_err());
        let short = b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nabc";
        assert!(parse_response(short, true).is_err());
        let redirect = parse_response(b"HTTP/1.1 302 Found\r\nLocation: /x\r\nContent-Length: 0\r\n\r\n", false).expect("p").expect("c");
        assert!(redirect.is_redirect());
        // A close-delimited body can never be reused.
        assert!(!parse_response(raw, true).expect("p").expect("c").keep_alive());
    }

    #[test]
    fn request_shape() {
        let url = Url::parse("http://h:81/p?q=1").expect("url");
        let get = String::from_utf8(build_request(&url, "a=b", None, Validators::default(), None)).expect("text");
        assert!(get.starts_with("GET /p?q=1 HTTP/1.1\r\nHost: h:81\r\n"));
        assert!(get.contains("Cookie: a=b\r\n") && get.ends_with("\r\n\r\n"));
        assert!(get.contains("Connection: keep-alive") && get.contains("Accept-Encoding: gzip, deflate"));
        let post = build_request(&url, "", Some(("application/x-www-form-urlencoded", b"x=1")), Validators::default(), None);
        assert!(post.starts_with(b"POST /p?q=1") && post.ends_with(b"\r\n\r\nx=1"));
        let conditional =
            String::from_utf8(build_request(&url, "", None, Validators { etag: Some("\"v1\""), last_modified: None }, None)).expect("text");
        assert!(conditional.contains("If-None-Match: \"v1\""));
        // A CORS subresource carries the document origin; a no-cors request does not.
        let cors = String::from_utf8(build_request(&url, "", None, Validators::default(), Some("http://a.example"))).expect("text");
        assert!(cors.contains("Origin: http://a.example\r\n"));
        assert!(!get.contains("Origin:"));
    }

    #[test]
    fn control_characters_cannot_reach_request_headers() {
        // A bare CR does not split a line in this parser, so it must be rejected
        // explicitly instead of being stored in a cookie and emitted in a later
        // `Cookie:` header.
        let raw = b"HTTP/1.1 200 OK\r\nset-cookie: a=b\rX-Injected: yes\r\ncontent-length: 0\r\n\r\n";
        let response = parse_response(raw, false).expect("parse").expect("complete");
        assert!(response.header("set-cookie").is_none());

        let mut jar = Cookies::default();
        jar.store("example.com", "a=b\rX-Injected: yes");
        jar.store("example.com", "a=b\nX-Injected: yes");
        jar.store("example.com", "a;b=c");
        assert!(jar.entries().is_empty());
        jar.store("example.com", "session=abc==");
        assert_eq!(jar.header_for("example.com"), "session=abc==");
        jar.load("example.com", "next", "1\r\nInjected: yes");
        assert_eq!(jar.entries().len(), 1);
    }

    #[test]
    fn http_only_cookies_are_sent_but_hidden_from_scripts() {
        let mut jar = Cookies::default();
        jar.store("example.com", "secret=1; HttpOnly; Path=/");
        jar.store("example.com", "visible=2; Path=/");
        assert_eq!(jar.header_for("example.com"), "secret=1; visible=2");
        assert_eq!(jar.script_header_for("example.com"), "visible=2");
    }

    #[test]
    fn streaming_head_is_available_before_the_body_ends() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nX-Test: 1\r\n\r\nhello";
        let head = parse_response_head(raw).expect("parse").expect("head");
        assert_eq!((head.status, head.body_start, head.framing()), (200, 50, Framing::ContentLength(10)));
        assert_eq!(head.header("x-test"), Some("1"));
        assert!(parse_response_head(b"HTTP/1.1 200 OK\r\nX: y\r\n").expect("parse").is_none());
        let chunked = parse_response_head(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n").expect("p").expect("h");
        assert_eq!(chunked.framing(), Framing::Chunked);
        let close = parse_response_head(b"HTTP/1.0 200 OK\r\n\r\npartial").expect("p").expect("h");
        assert_eq!(close.framing(), Framing::Close);
        let empty = parse_response_head(b"HTTP/1.1 204 No Content\r\n\r\n").expect("p").expect("h");
        assert_eq!(empty.framing(), Framing::None);
    }

    #[test]
    fn script_fetch_request_asks_for_identity_and_sends_a_body() {
        let url = Url::parse("http://h:81/api?q=1").expect("url");
        let get = String::from_utf8(build_fetch_request(&url, "a=b", "GET", &[], None, None)).expect("text");
        assert!(get.starts_with("GET /api?q=1 HTTP/1.1\r\nHost: h:81\r\n"));
        assert!(get.contains("Cookie: a=b\r\n") && get.contains("Accept-Encoding: identity"));
        assert!(!get.contains("Origin:"));
        let post = build_fetch_request(&url, "", "POST", &[(String::from("X-Test"), String::from("1"))], Some(b"x=1"), None);
        assert!(post.starts_with(b"POST /api?q=1"));
        assert!(post.windows(3).any(|w| w == b"x=1") && String::from_utf8_lossy(&post).contains("X-Test: 1\r\n"));
        let cross = String::from_utf8(build_fetch_request(&url, "", "GET", &[], None, Some("http://a.example"))).expect("text");
        assert!(cross.contains("Origin: http://a.example\r\n"));
    }

    #[test]
    fn a_script_cannot_forge_framing_or_origin_headers() {
        let url = Url::parse("http://h/api").expect("url");
        let forged = alloc::vec![
            (String::from("Origin"), String::from("http://evil.example")),
            (String::from("Cookie"), String::from("session=stolen")),
            (String::from("Host"), String::from("evil.example")),
            (String::from("Content-Length"), String::from("999")),
            (String::from("Connection"), String::from("close")),
            (String::from("Access-Control-Request-Method"), String::from("DELETE")),
            (String::from("X-Kept"), String::from("1")),
        ];
        let request = String::from_utf8(build_fetch_request(&url, "real=1", "GET", &forged, None, Some("http://a.example"))).expect("text");
        assert!(request.contains("Origin: http://a.example\r\n") && !request.contains("evil.example"));
        assert!(request.contains("Cookie: real=1\r\n") && !request.contains("session=stolen"));
        assert!(request.contains("Host: h\r\n") && !request.contains("Content-Length: 999"));
        assert!(request.contains("X-Kept: 1\r\n") && !request.contains("Access-Control-Request-Method"));
        assert!(!header_allowed_from_script("Origin"));
        assert!(!header_allowed_from_script("cookie"));
        assert!(!header_allowed_from_script("Sec-Fetch-Site"));
        assert!(header_allowed_from_script("Authorization"));
    }

    #[test]
    fn request_methods_and_preflights_are_bounded_and_well_formed() {
        assert!(method_ok("GET") && method_ok("PATCH") && method_ok("M-SEARCH"));
        assert!(!method_ok("GET / HTTP/1.1\r\nHost: x"));
        assert!(!method_ok(""));
        assert!(!method_ok("GET\r\nInjected: yes"));
        let url = Url::parse("http://h:81/api").expect("url");
        let preflight = String::from_utf8(build_preflight_request(
            &url,
            "http://a.example",
            "POST",
            &[String::from("x-stoat"), String::from("x-other")],
        ))
        .expect("text");
        assert!(preflight.starts_with("OPTIONS /api HTTP/1.1\r\nHost: h:81\r\n"));
        assert!(preflight.contains("Origin: http://a.example\r\n"));
        assert!(preflight.contains("Access-Control-Request-Method: POST\r\n"));
        assert!(preflight.contains("Access-Control-Request-Headers: x-stoat, x-other\r\n"));
        assert!(!preflight.contains("Cookie:"));
        // A method containing a request line cannot produce a second request.
        let hostile = build_preflight_request(&url, "http://a.example", "POST\r\nX: y", &[]);
        assert!(!String::from_utf8_lossy(&hostile).contains("X: y"));
    }

    #[test]
    fn a_credentialed_cors_response_can_store_its_cookie() {
        // The exact wire response the browser gate's second origin sends for a
        // `credentials: "include"` request that grants the origin.
        let raw = b"HTTP/1.1 200 X\r\nContent-Type: text/plain\r\nContent-Length: 15\r\nConnection: close\r\nAccess-Control-Allow-Origin: http://10.0.2.2:8081\r\nVary: Origin\r\nAccess-Control-Allow-Credentials: true\r\nSet-Cookie: cors_allowed=1; Path=/\r\n\r\ncors-cookie-set";
        let head = parse_response_head(raw).expect("parse").expect("head");
        assert_eq!(head.set_cookies().collect::<Vec<_>>(), ["cors_allowed=1; Path=/"]);
        let mut jar = Cookies::default();
        jar.store("10.0.2.2", "wapi_client=choco");
        for cookie in head.set_cookies() {
            jar.store("10.0.2.2", cookie);
        }
        assert!(jar.header_for("10.0.2.2").contains("cors_allowed=1"));
        assert!(jar.header_for("10.0.2.2").contains("wapi_client=choco"));
    }

    #[test]
    fn header_count_and_size_are_bounded() {
        let mut counted = Vec::from(&b"HTTP/1.1 200 OK\r\n"[..]);
        for _ in 0..300 {
            counted.extend_from_slice(b"X: y\r\n");
        }
        counted.extend_from_slice(b"\r\n");
        let response = parse_response(&counted, true).expect("parse").expect("complete");
        assert_eq!(response.headers.len(), MAX_HEADERS);

        let mut huge = Vec::from(&b"HTTP/1.1 200 OK\r\n"[..]);
        for _ in 0..12_000 {
            huge.extend_from_slice(b"X: y\r\n");
        }
        huge.extend_from_slice(b"\r\n");
        assert_eq!(parse_response(&huge, false), Err("the response headers are too large"));
    }

    #[test]
    fn cookies_scope_and_delete() {
        let mut jar = Cookies::default();
        jar.store("www.example.com", "id=1; Path=/; Domain=example.com");
        jar.store("www.example.com", "theme=dark");
        jar.store("evil.com", "x=1; Domain=example.com");
        assert_eq!(jar.header_for("api.example.com"), "id=1");
        assert_eq!(jar.header_for("www.example.com"), "id=1; theme=dark");
        assert_eq!(jar.header_for("evil.com"), "x=1");
        jar.store("www.example.com", "id=; Domain=example.com; Max-Age=0");
        assert_eq!(jar.header_for("www.example.com"), "theme=dark");
    }

    fn gzip_of(text: &[u8]) -> Vec<u8> {
        let deflated = miniz_oxide::deflate::compress_to_vec(text, 6);
        let mut out = alloc::vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
        out.extend_from_slice(&deflated);
        out.extend_from_slice(&crc32(text).to_le_bytes());
        out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        out
    }

    #[test]
    fn gzip_and_deflate_round_trip_and_reject_corruption() {
        let text = b"<html><body>compressed page</body></html>";
        let gz = gzip_of(text);
        let headers = alloc::vec![(String::from("content-encoding"), String::from("gzip"))];
        assert_eq!(decode_body(&headers, gz.clone()).expect("gzip"), text);
        let mut corrupt = gz.clone();
        let at = corrupt.len() - 3;
        corrupt[at] ^= 0xff;
        assert!(decode_body(&headers, corrupt).is_err());
        let deflated = miniz_oxide::deflate::compress_to_vec(text, 6);
        let headers = alloc::vec![(String::from("content-encoding"), String::from("deflate"))];
        assert_eq!(decode_body(&headers, deflated).expect("deflate"), text);
        let unknown = alloc::vec![(String::from("content-encoding"), String::from("br"))];
        assert!(decode_body(&unknown, text.to_vec()).is_err());
        // A compression bomb is bounded by MAX_RESPONSE.
        let zeros = alloc::vec![0u8; MAX_RESPONSE + 1];
        let bomb = gzip_of(&zeros);
        assert!(decode_body(&deflate_headers("gzip"), bomb).is_err());
    }

    fn deflate_headers(coding: &str) -> Vec<(String, String)> {
        alloc::vec![(String::from("content-encoding"), String::from(coding))]
    }

    #[test]
    fn cache_policy_is_conservative() {
        let response = |status: u16, headers: &[(&str, &str)]| Response {
            status,
            headers: headers.iter().map(|(k, v)| (String::from(*k), String::from(*v))).collect(),
            body: Vec::new(),
            version: (1, 1),
        };
        assert_eq!(
            cache_policy(&response(200, &[("cache-control", "max-age=60")]), false),
            CachePolicy { store: true, max_age_s: 60, has_validator: false }
        );
        assert_eq!(cache_policy(&response(200, &[("cache-control", "no-store")]), false).store, false);
        assert_eq!(cache_policy(&response(200, &[("cache-control", "private, max-age=60")]), false).store, false);
        assert_eq!(cache_policy(&response(200, &[("cache-control", "max-age=60")]), true).store, false);
        assert_eq!(cache_policy(&response(200, &[("set-cookie", "a=b")]), false).store, false);
        assert_eq!(cache_policy(&response(200, &[("vary", "Cookie")]), false).store, false);
        // A validator alone is useful: every use revalidates.
        let policy = cache_policy(&response(200, &[("etag", "\"x\""), ("cache-control", "no-cache")]), false);
        assert_eq!(policy, CachePolicy { store: true, max_age_s: 0, has_validator: true });
        // No freshness and no validator is not storable.
        assert_eq!(cache_policy(&response(200, &[]), false).store, false);
        assert_eq!(cache_policy(&response(404, &[("cache-control", "max-age=60")]), false).store, false);
        assert_eq!(cache_policy(&response(200, &[("cache-control", "immutable, max-age=31536000")]), false).max_age_s, 31_536_000);
    }
}
