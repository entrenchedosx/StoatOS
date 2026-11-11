//! HTTP/1.1 response parsing.
//!
//! The parser is deliberately strict about framing and deliberately bounded:
//! every line and body read has a ceiling, so a hostile server cannot force
//! unbounded allocation.

use std::io::BufRead;

use tigerweb_core::{LimitExceeded, LimitKind, ResourceLimits};
use tigerweb_url::Url;

use crate::NetError;

/// A decoded `Content-Type` header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentType {
    pub mime: String,
    pub charset: Option<String>,
}

impl ContentType {
    pub fn is_html(&self) -> bool {
        self.mime == "text/html" || self.mime == "application/xhtml+xml"
    }
}

/// Parse a `Content-Type` value (`text/html; charset=utf-8`).
pub fn parse_content_type(value: &str) -> ContentType {
    let mut parts = value.split(';');
    let mime = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let mut charset = None;
    for parameter in parts {
        let parameter = parameter.trim();
        if let Some((name, value)) = parameter.split_once('=') {
            if name.trim().eq_ignore_ascii_case("charset") {
                charset = Some(value.trim().trim_matches('"').to_ascii_lowercase());
            }
        }
    }
    ContentType { mime, charset }
}

/// A completed HTTP response.
#[derive(Clone, Debug)]
pub struct Response {
    /// Final URL after redirects.
    pub url: Option<Url>,
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub content_type: Option<ContentType>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(header, _)| header.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn is_redirect(&self) -> bool {
        matches!(self.status, 301 | 302 | 303 | 307 | 308)
    }

    pub fn is_html(&self) -> bool {
        self.content_type.as_ref().map(ContentType::is_html).unwrap_or_else(|| {
            self.body.trim_ascii_start().starts_with(b"<!doctype html") || self.body.trim_ascii_start().starts_with(b"<html")
        })
    }

    pub fn text_lossy(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

type HeaderList = Vec<(String, String)>;
type ResponseHead = (u16, String, HeaderList);

pub(crate) struct ParsedResponse {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub content_type: Option<ContentType>,
}

const MAX_STATUS_LINE: usize = 1024;
const MAX_CHUNK_LINE: usize = 256;

/// Read and parse one response. `reader` must be positioned at the status line.
pub(crate) fn read_response(reader: &mut dyn BufRead, limits: &ResourceLimits) -> Result<ParsedResponse, NetError> {
    let (status, reason, headers) = read_head(reader, limits)?;
    let content_type =
        headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("content-type")).map(|(_, value)| parse_content_type(value));

    let body = if status / 100 == 1 || status == 204 || status == 304 {
        Vec::new()
    } else if is_chunked(&headers) {
        read_chunked_body(reader, limits)?
    } else if let Some(length) = content_length(&headers, limits)? {
        if length > limits.max_response_bytes {
            return Err(NetError::Limit(LimitExceeded::new(LimitKind::ResponseBytes, limits.max_response_bytes, length)));
        }
        read_exact_body(reader, length)?
    } else {
        read_to_end_limited(reader, limits.max_response_bytes)?
    };

    Ok(ParsedResponse { status, reason, headers, body, content_type })
}

fn read_head(reader: &mut dyn BufRead, limits: &ResourceLimits) -> Result<ResponseHead, NetError> {
    let mut total = 0usize;
    let mut headers: Vec<(String, String)> = Vec::new();
    let status_line = read_line_bounded(reader, MAX_STATUS_LINE)?
        .ok_or_else(|| NetError::InvalidResponse("connection closed before status line".into()))?;
    total += status_line.len();
    if total > limits.max_header_bytes {
        return Err(NetError::Limit(LimitExceeded::new(LimitKind::HeaderBytes, limits.max_header_bytes, total)));
    }

    let status_text = String::from_utf8_lossy(&status_line);
    let status_text = status_text.trim_end_matches(['\r', '\n']);
    let (status, reason) = parse_status_line(status_text)?;

    loop {
        let line = match read_line_bounded(reader, limits.max_header_bytes)? {
            Some(line) => line,
            None => return Err(NetError::InvalidResponse("connection closed inside headers".into())),
        };
        total += line.len();
        if total > limits.max_header_bytes {
            return Err(NetError::Limit(LimitExceeded::new(LimitKind::HeaderBytes, limits.max_header_bytes, total)));
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(['\r', '\n']);
        if text.is_empty() {
            break;
        }
        if headers.len() >= limits.max_header_count {
            return Err(NetError::Limit(LimitExceeded::new(LimitKind::HeaderCount, limits.max_header_count, headers.len() + 1)));
        }
        if text.starts_with(' ') || text.starts_with('\t') {
            return Err(NetError::InvalidResponse("obsolete header folding is not supported".into()));
        }
        let (name, value) = text.split_once(':').ok_or_else(|| NetError::InvalidResponse(format!("header without ':' ({text:?})")))?;
        if !is_valid_header_name(name) {
            return Err(NetError::InvalidResponse(format!("invalid header name {name:?}")));
        }
        if value.chars().any(|ch| ch.is_control() && ch != '\t') {
            return Err(NetError::InvalidResponse(format!("control character in header {name:?}")));
        }
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }

    Ok((status, reason, headers))
}

fn parse_status_line(line: &str) -> Result<(u16, String), NetError> {
    let mut parts = line.splitn(3, ' ');
    let version = parts.next().unwrap_or("");
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(NetError::InvalidResponse(format!("unsupported HTTP version {version:?}")));
    }
    let code_text = parts.next().ok_or_else(|| NetError::InvalidResponse("missing status code".into()))?;
    if code_text.len() != 3 || !code_text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(NetError::InvalidResponse(format!("invalid status code {code_text:?}")));
    }
    let code: u16 = code_text.parse().map_err(|_| NetError::InvalidResponse("invalid status code".into()))?;
    if !(100..=599).contains(&code) {
        return Err(NetError::InvalidResponse(format!("status code out of range: {code}")));
    }
    let reason = parts.next().unwrap_or("").trim().to_string();
    Ok((code, reason))
}

fn is_valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~')
        })
}

fn is_chunked(headers: &[(String, String)]) -> bool {
    headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding") && value.split(',').any(|coding| coding.trim().eq_ignore_ascii_case("chunked"))
    })
}

fn content_length(headers: &[(String, String)], limits: &ResourceLimits) -> Result<Option<usize>, NetError> {
    let mut found = None;
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("content-length") {
            continue;
        }
        let length: usize = value.trim().parse().map_err(|_| NetError::InvalidResponse(format!("invalid Content-Length {value:?}")))?;
        if let Some(existing) = found {
            if existing != length {
                return Err(NetError::InvalidResponse("conflicting Content-Length headers".into()));
            }
        }
        found = Some(length);
    }
    if let Some(length) = found {
        if length > limits.max_response_bytes {
            return Err(NetError::Limit(LimitExceeded::new(LimitKind::ResponseBytes, limits.max_response_bytes, length)));
        }
    }
    Ok(found)
}

fn read_line_bounded(reader: &mut dyn BufRead, max: usize) -> Result<Option<Vec<u8>>, NetError> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match reader.read(&mut byte) {
            Ok(0) => {
                return Ok(if line.is_empty() { None } else { Some(line) });
            }
            Ok(_) => {
                line.push(byte[0]);
                if byte[0] == b'\n' {
                    return Ok(Some(line));
                }
                if line.len() > max {
                    return Err(NetError::Limit(LimitExceeded::new(LimitKind::HeaderBytes, max, line.len())));
                }
            }
            Err(err) => return Err(NetError::from(err)),
        }
    }
}

fn read_exact_body(reader: &mut dyn BufRead, length: usize) -> Result<Vec<u8>, NetError> {
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).map_err(|err| {
        if err.kind() == std::io::ErrorKind::UnexpectedEof {
            NetError::InvalidResponse("connection closed before body completed".into())
        } else {
            NetError::from(err)
        }
    })?;
    Ok(body)
}

fn read_to_end_limited(reader: &mut dyn BufRead, limit: usize) -> Result<Vec<u8>, NetError> {
    let mut body = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = reader.read(&mut buffer).map_err(NetError::from)?;
        if read == 0 {
            break;
        }
        if body.len() + read > limit {
            return Err(NetError::Limit(LimitExceeded::new(LimitKind::ResponseBytes, limit, body.len() + read)));
        }
        body.extend_from_slice(&buffer[..read]);
    }
    Ok(body)
}

fn read_chunked_body(reader: &mut dyn BufRead, limits: &ResourceLimits) -> Result<Vec<u8>, NetError> {
    let mut body = Vec::new();
    loop {
        let line = read_line_bounded(reader, MAX_CHUNK_LINE)?
            .ok_or_else(|| NetError::InvalidResponse("connection closed inside chunked body".into()))?;
        let text = String::from_utf8_lossy(&line);
        let size_text = text.trim_end_matches(['\r', '\n']).split(';').next().unwrap_or("").trim();
        let size =
            usize::from_str_radix(size_text, 16).map_err(|_| NetError::InvalidResponse(format!("invalid chunk size {size_text:?}")))?;
        if size == 0 {
            read_trailers(reader, limits)?;
            break;
        }
        if body.len() + size > limits.max_response_bytes {
            return Err(NetError::Limit(LimitExceeded::new(LimitKind::ResponseBytes, limits.max_response_bytes, body.len() + size)));
        }
        let mut chunk = vec![0u8; size];
        reader.read_exact(&mut chunk).map_err(|err| {
            if err.kind() == std::io::ErrorKind::UnexpectedEof {
                NetError::InvalidResponse("connection closed inside chunk".into())
            } else {
                NetError::from(err)
            }
        })?;
        body.extend_from_slice(&chunk);
        read_chunk_terminator(reader)?;
    }
    Ok(body)
}

fn read_chunk_terminator(reader: &mut dyn BufRead) -> Result<(), NetError> {
    let mut byte = [0u8; 1];
    reader.read_exact(&mut byte).map_err(NetError::from)?;
    if byte[0] == b'\n' {
        return Ok(());
    }
    if byte[0] != b'\r' {
        return Err(NetError::InvalidResponse("missing CRLF after chunk data".into()));
    }
    reader.read_exact(&mut byte).map_err(NetError::from)?;
    if byte[0] != b'\n' {
        return Err(NetError::InvalidResponse("missing LF after chunk data".into()));
    }
    Ok(())
}

fn read_trailers(reader: &mut dyn BufRead, limits: &ResourceLimits) -> Result<(), NetError> {
    let mut total = 0usize;
    loop {
        let line = read_line_bounded(reader, limits.max_header_bytes)?
            .ok_or_else(|| NetError::InvalidResponse("connection closed inside chunk trailers".into()))?;
        total += line.len();
        if total > limits.max_header_bytes {
            return Err(NetError::Limit(LimitExceeded::new(LimitKind::HeaderBytes, limits.max_header_bytes, total)));
        }
        let text = String::from_utf8_lossy(&line);
        if text.trim_end_matches(['\r', '\n']).is_empty() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn parse(raw: &[u8], limits: &ResourceLimits) -> Result<ParsedResponse, NetError> {
        let mut cursor = Cursor::new(raw.to_vec());
        read_response(&mut cursor, limits)
    }

    #[test]
    fn parses_content_length_response() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Type: text/html; charset=utf-8\r\n\r\nhello";
        let response = parse(raw, &ResourceLimits::default()).unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.reason, "OK");
        assert_eq!(response.body, b"hello");
        assert_eq!(response.content_type, Some(ContentType { mime: "text/html".into(), charset: Some("utf-8".into()) }));
    }

    #[test]
    fn parses_chunked_response_with_trailers() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
                    5\r\nhello\r\n6\r\n world\r\n0\r\nX-Trailer: 1\r\n\r\n";
        let response = parse(raw, &ResourceLimits::default()).unwrap();
        assert_eq!(response.body, b"hello world");
    }

    #[test]
    fn reads_until_eof_without_framing() {
        let raw = b"HTTP/1.0 200 OK\r\n\r\nunframed body";
        let response = parse(raw, &ResourceLimits::default()).unwrap();
        assert_eq!(response.body, b"unframed body");
    }

    #[test]
    fn enforces_body_size_limit() {
        let limits = ResourceLimits::tiny_for_tests();
        let raw = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", limits.max_response_bytes + 10);
        let result = parse(raw.as_bytes(), &limits);
        assert!(matches!(
            result,
            Err(NetError::Limit(err)) if err.kind == LimitKind::ResponseBytes
        ));
    }

    #[test]
    fn enforces_chunked_size_limit() {
        let limits = ResourceLimits::tiny_for_tests();
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nFFFF\r\n";
        let result = parse(raw, &limits);
        assert!(matches!(
            result,
            Err(NetError::Limit(err)) if err.kind == LimitKind::ResponseBytes
        ));
    }

    #[test]
    fn rejects_malformed_status_and_headers() {
        for raw in [
            &b"NOTHTTP 200 OK\r\n\r\n"[..],
            &b"HTTP/1.1 XX OK\r\n\r\n"[..],
            &b"HTTP/1.1 999 Nope\r\n\r\n"[..],
            &b"HTTP/1.1 200 OK\r\nBad Header: x\r\n\r\n"[..],
            &b"HTTP/1.1 200 OK\r\nNoColon\r\n\r\n"[..],
        ] {
            assert!(
                matches!(parse(raw, &ResourceLimits::default()), Err(NetError::InvalidResponse(_))),
                "expected rejection for {:?}",
                String::from_utf8_lossy(raw)
            );
        }
    }

    #[test]
    fn enforces_header_limits() {
        let limits = ResourceLimits::tiny_for_tests();
        let mut raw = String::from("HTTP/1.1 200 OK\r\n");
        for index in 0..20 {
            raw.push_str(&format!("X-H{index}: value\r\n"));
        }
        raw.push_str("\r\n");
        assert!(matches!(parse(raw.as_bytes(), &limits), Err(NetError::Limit(_))));
    }

    #[test]
    fn status_without_length_and_no_body_is_empty() {
        let raw = b"HTTP/1.1 204 No Content\r\n\r\n";
        let response = parse(raw, &ResourceLimits::default()).unwrap();
        assert!(response.body.is_empty());
    }

    #[test]
    fn content_type_parser_is_case_insensitive() {
        let parsed = parse_content_type("Text/HTML; Charset=\"UTF-8\"; boundary=x");
        assert_eq!(parsed.mime, "text/html");
        assert_eq!(parsed.charset.as_deref(), Some("utf-8"));
        assert!(parsed.is_html());
    }
}
