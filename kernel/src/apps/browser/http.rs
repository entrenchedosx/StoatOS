//! HTTP/1.1 messages: request building and response parsing (content length,
//! chunked transfer, redirects, cookies). No I/O happens here.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::url::Url;

/// Largest response the browser accepts.
pub const MAX_RESPONSE: usize = 8 * 1024 * 1024;
/// Header block and count bounds: a hostile server must not be able to turn a
/// small response into millions of allocated header strings.
const MAX_HEAD: usize = 64 * 1024;
const MAX_HEADERS: usize = 256;
const USER_AGENT: &str = "Mozilla/5.0 (TigerOS; x86_64) TigerBrowser/1.0";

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
}

/// Builds a request. `body` is `Some((content_type, bytes))` for POST.
pub fn build_request(url: &Url, cookies: &str, body: Option<(&str, &[u8])>) -> Vec<u8> {
    let method = if body.is_some() { "POST" } else { "GET" };
    let mut text = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {USER_AGENT}\r\nAccept: text/html,text/plain,*/*;q=0.8\r\nAccept-Encoding: identity\r\nConnection: close\r\n",
        url.path,
        url.host_header()
    );
    if !cookies.is_empty() {
        text.push_str(&format!("Cookie: {cookies}\r\n"));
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

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() || from > haystack.len() - needle.len() {
        return None;
    }
    (from..=haystack.len() - needle.len()).find(|&i| &haystack[i..i + needle.len()] == needle)
}

fn parse_head(head: &str) -> Option<(u16, Vec<(String, String)>)> {
    let mut lines = head.split("\r\n");
    let status_line = lines.next()?;
    let mut parts = status_line.split(' ');
    if !parts.next()?.starts_with("HTTP/") {
        return None;
    }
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
    Some((status, headers))
}

fn header_of<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
}

/// Decodes a chunked body. `None` means the body is not complete yet or is malformed.
fn decode_chunked(body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    loop {
        let line_end = find(body, b"\r\n", at)?;
        let size_text = core::str::from_utf8(&body[at..line_end]).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        at = line_end + 2;
        if size == 0 {
            // Trailers end with a blank line.
            return if find(body, b"\r\n", at).is_some() { Some(out) } else { None };
        }
        // Both additions are attacker-controlled: a chunk size of usize::MAX
        // must be rejected, not wrapped into a smaller (apparently valid) end.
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
    let (status, headers) = parse_head(head).ok_or("the server did not answer with HTTP")?;
    let body = &raw[head_end + 4..];
    let no_body = status / 100 == 1 || status == 204 || status == 304;
    let chunked = header_of(&headers, "transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let decoded = if no_body {
        Some(Vec::new())
    } else if chunked {
        match decode_chunked(body) {
            Some(bytes) => Some(bytes),
            None if closed => return Err("the response ended in the middle of a chunk"),
            None => None,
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
    Ok(decoded.map(|body| Response { status, headers, body }))
}

/// A cookie jar scoped by host (no path or expiry logic beyond deletion).
#[derive(Clone, Debug, Default)]
pub struct Cookies {
    entries: Vec<(String, String, String)>,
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
            }
        }
        self.entries.retain(|(d, n, _)| !(d == &domain && n == name));
        if !delete && self.entries.len() < 256 {
            self.entries.push((domain, String::from(name), String::from(value)));
        }
    }

    /// The `Cookie` header value for a request to `host`.
    pub fn header_for(&self, host: &str) -> String {
        let mut out = String::new();
        for (domain, name, value) in &self.entries {
            if host == domain || host.ends_with(&format!(".{domain}")) {
                if !out.is_empty() {
                    out.push_str("; ");
                }
                out.push_str(&format!("{name}={value}"));
            }
        }
        out
    }

    pub fn entries(&self) -> &[(String, String, String)] {
        &self.entries
    }

    pub fn load(&mut self, domain: &str, name: &str, value: &str) {
        if self.entries.len() < 256 && cookie_name_ok(domain) && cookie_name_ok(name) && cookie_value_ok(value) {
            self.entries.push((String::from(domain), String::from(name), String::from(value)));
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
    }

    #[test]
    fn chunked_response() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n5;x=1\r\npedia\r\n0\r\n\r\n";
        let response = parse_response(raw, false).expect("parse").expect("complete");
        assert_eq!(response.body, b"Wikipedia");
        assert_eq!(parse_response(&raw[..raw.len() - 4], false), Ok(None));
        assert!(parse_response(&raw[..raw.len() - 4], true).is_err());
    }

    #[test]
    fn oversized_chunk_length_is_rejected_without_overflow() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\nx";
        assert_eq!(parse_response(raw, false), Ok(None));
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
    }

    #[test]
    fn request_shape() {
        let url = Url::parse("http://h:81/p?q=1").expect("url");
        let get = String::from_utf8(build_request(&url, "a=b", None)).expect("text");
        assert!(get.starts_with("GET /p?q=1 HTTP/1.1\r\nHost: h:81\r\n"));
        assert!(get.contains("Cookie: a=b\r\n") && get.ends_with("\r\n\r\n"));
        let post = build_request(&url, "", Some(("application/x-www-form-urlencoded", b"x=1")));
        assert!(post.starts_with(b"POST /p?q=1") && post.ends_with(b"\r\n\r\nx=1"));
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
}
