//! URL parsing, normalisation and resolution.

use std::fmt;

/// Hard ceiling for a single URL, independent of `ResourceLimits`.
pub const MAX_SUPPORTED_URL_LENGTH: usize = 8 * 1024;

/// Reasons a URL could not be accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UrlError {
    Empty,
    TooLong { length: usize, max: usize },
    InvalidCharacter(char),
    MissingScheme,
    UnsupportedScheme(String),
    MissingAuthority,
    EmptyHost,
    InvalidHost(String),
    InvalidPort,
    InvalidPath(String),
    InvalidPercentEncoding,
    InvalidUtf8,
    NotAFileUrl,
    InvalidFileHost(String),
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UrlError::Empty => write!(f, "URL is empty"),
            UrlError::TooLong { length, max } => {
                write!(f, "URL is {length} bytes, maximum is {max}")
            }
            UrlError::InvalidCharacter(c) => {
                write!(f, "URL contains a disallowed control character (U+{:04X})", *c as u32)
            }
            UrlError::MissingScheme => write!(f, "URL has no scheme"),
            UrlError::UnsupportedScheme(scheme) => {
                write!(f, "unsupported URL scheme '{scheme}' (expected http, https or file)")
            }
            UrlError::MissingAuthority => write!(f, "URL is missing '//' authority"),
            UrlError::EmptyHost => write!(f, "URL host is empty"),
            UrlError::InvalidHost(host) => write!(f, "invalid host '{host}'"),
            UrlError::InvalidPort => write!(f, "invalid port"),
            UrlError::InvalidPath(path) => write!(f, "invalid path '{path}'"),
            UrlError::InvalidPercentEncoding => write!(f, "invalid percent-encoding"),
            UrlError::InvalidUtf8 => write!(f, "percent-decoded data is not valid UTF-8"),
            UrlError::NotAFileUrl => write!(f, "URL is not a file URL"),
            UrlError::InvalidFileHost(host) => {
                write!(f, "file URL host '{host}' is not local")
            }
        }
    }
}

impl std::error::Error for UrlError {}

/// A parsed, normalised absolute URL.
///
/// The fragment is stored but never sent to the network layer; callers that
/// fetch should use [`Url::without_fragment`] or rely on the client to strip it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Url {
    scheme: String,
    username: String,
    password: Option<String>,
    host: Option<String>,
    port: Option<u16>,
    path: String,
    query: Option<String>,
    fragment: Option<String>,
}

impl Url {
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    pub fn password(&self) -> Option<&str> {
        self.password.as_deref()
    }

    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    /// Explicit port, if one was supplied and is not the scheme default.
    pub fn port(&self) -> Option<u16> {
        self.port
    }

    /// Port used for connections, applying scheme defaults.
    pub fn port_or_default(&self) -> Option<u16> {
        match (self.port, self.scheme.as_str()) {
            (Some(port), _) => Some(port),
            (None, "http") => Some(80),
            (None, "https") => Some(443),
            _ => None,
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn query(&self) -> Option<&str> {
        self.query.as_deref()
    }

    pub fn fragment(&self) -> Option<&str> {
        self.fragment.as_deref()
    }

    pub fn is_file(&self) -> bool {
        self.scheme == "file"
    }

    pub fn is_secure(&self) -> bool {
        self.scheme == "https" || self.scheme == "file"
    }

    /// True when the URL can be handed to the network stack.
    pub fn is_network_url(&self) -> bool {
        matches!(self.scheme.as_str(), "http" | "https") && self.host.is_some()
    }

    pub fn without_fragment(&self) -> Url {
        let mut url = self.clone();
        url.fragment = None;
        url
    }

    pub fn with_fragment(&self, fragment: Option<String>) -> Url {
        let mut url = self.clone();
        url.fragment = fragment;
        url
    }

    /// Parse an absolute URL.
    pub fn parse(input: &str) -> Result<Url, UrlError> {
        let trimmed = trim_url(input);
        if trimmed.is_empty() {
            return Err(UrlError::Empty);
        }
        if trimmed.len() > MAX_SUPPORTED_URL_LENGTH {
            return Err(UrlError::TooLong { length: trimmed.len(), max: MAX_SUPPORTED_URL_LENGTH });
        }
        if let Some(c) = trimmed.chars().find(|c| c.is_control()) {
            return Err(UrlError::InvalidCharacter(c));
        }

        let colon = trimmed.find(':').ok_or(UrlError::MissingScheme)?;
        let raw_scheme = &trimmed[..colon];
        if !is_valid_scheme(raw_scheme) {
            return Err(UrlError::MissingScheme);
        }
        let scheme = raw_scheme.to_ascii_lowercase();
        match scheme.as_str() {
            "http" | "https" | "file" => {}
            _ => return Err(UrlError::UnsupportedScheme(scheme)),
        }

        let rest = &trimmed[colon + 1..];
        let (rest, fragment) = split_fragment(rest);
        let (rest, query) = split_query(rest);

        match scheme.as_str() {
            "file" => parse_file(rest, query, fragment),
            _ => parse_http_like(&scheme, rest, query, fragment),
        }
    }

    /// Resolve a possibly-relative reference against this URL.
    ///
    /// Implements the RFC 3986 reference resolution algorithm for our three
    /// supported schemes. A reference with an absolute scheme is parsed
    /// standalone, so `javascript:` is rejected rather than passed through.
    pub fn resolve(&self, reference: &str) -> Result<Url, UrlError> {
        let reference = trim_url(reference);
        if reference.is_empty() {
            return Ok(self.without_fragment());
        }
        if reference.len() > MAX_SUPPORTED_URL_LENGTH {
            return Err(UrlError::TooLong { length: reference.len(), max: MAX_SUPPORTED_URL_LENGTH });
        }
        if let Some(c) = reference.chars().find(|c| c.is_control()) {
            return Err(UrlError::InvalidCharacter(c));
        }

        if let Some(colon) = reference.find(':') {
            if is_valid_scheme(&reference[..colon]) {
                return Url::parse(reference);
            }
        }

        if let Some(network_path) = reference.strip_prefix("//") {
            return Url::parse(&format!("{}://{}", self.scheme, network_path));
        }

        let (rest, fragment) = split_fragment(reference);
        let (rest, query) = split_query(rest);

        if rest.is_empty() {
            let mut url = self.clone();
            if query.is_some() {
                url.query = query;
            }
            url.fragment = fragment;
            return Ok(url);
        }

        let merged_path = if rest.starts_with('/') || rest.starts_with('\\') {
            normalize_path(rest)?
        } else {
            let base_dir = match self.path.rfind('/') {
                Some(idx) => &self.path[..=idx],
                None => "/",
            };
            normalize_path(&format!("{base_dir}{rest}"))?
        };

        Ok(Url {
            scheme: self.scheme.clone(),
            username: self.username.clone(),
            password: self.password.clone(),
            host: self.host.clone(),
            port: self.port,
            path: merged_path,
            query,
            fragment,
        })
    }

    /// The decoded path of a `file:` URL, without host-specific conversion.
    ///
    /// On Windows `file:///C:/pages/index.html` yields `/C:/pages/index.html`.
    /// The platform layer is responsible for turning that into a VFS path.
    pub fn file_path_string(&self) -> Result<String, UrlError> {
        if !self.is_file() {
            return Err(UrlError::NotAFileUrl);
        }
        match self.host.as_deref() {
            None | Some("") | Some("localhost") => {}
            Some(host) => return Err(UrlError::InvalidFileHost(host.to_string())),
        }
        percent_decode(&self.path)
    }

    /// Build a `file:` URL from a host-style absolute path string.
    ///
    /// Accepts `C:/dir/page.html`, `/home/user/page.html` or the Windows
    /// backslash form; the result is a normalised `file:///...` URL.
    pub fn from_file_path_string(path: &str) -> Result<Url, UrlError> {
        let mut normalized = path.replace('\\', "/");
        if normalized.starts_with("//") {
            // UNC path: keep the extra slash for the authority-less form.
            normalized = normalized[1..].to_string();
        }
        if !normalized.starts_with('/') {
            normalized.insert(0, '/');
        }
        let encoded = encode_path(&normalized)?;
        let path = remove_dot_segments(&encoded);
        Ok(Url {
            scheme: "file".to_string(),
            username: String::new(),
            password: None,
            host: None,
            port: None,
            path,
            query: None,
            fragment: None,
        })
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:", self.scheme)?;
        match self.scheme.as_str() {
            "file" => {
                write!(f, "//")?;
                if let Some(host) = &self.host {
                    write!(f, "{host}")?;
                }
            }
            _ => {
                write!(f, "//")?;
                if !self.username.is_empty() {
                    write!(f, "{}", encode_component(&self.username, USERINFO_ALLOWED))?;
                    if let Some(password) = &self.password {
                        write!(f, ":{}", encode_component(password, USERINFO_ALLOWED))?;
                    }
                    write!(f, "@")?;
                }
                if let Some(host) = &self.host {
                    write!(f, "{host}")?;
                }
                if let Some(port) = self.port {
                    write!(f, ":{port}")?;
                }
            }
        }
        write!(f, "{}", self.path)?;
        if let Some(query) = &self.query {
            write!(f, "?{query}")?;
        }
        if let Some(fragment) = &self.fragment {
            write!(f, "#{fragment}")?;
        }
        Ok(())
    }
}

fn parse_http_like(scheme: &str, rest: &str, query: Option<String>, fragment: Option<String>) -> Result<Url, UrlError> {
    let after_slashes = rest.strip_prefix("//").ok_or(UrlError::MissingAuthority)?;
    let authority_end = after_slashes.find(['/', '\\']).unwrap_or(after_slashes.len());
    let authority = &after_slashes[..authority_end];
    let raw_path = &after_slashes[authority_end..];

    let (username, password, host, port) = parse_authority(authority)?;
    let path = normalize_path(raw_path)?;
    let port = match (scheme, port) {
        ("http", Some(80)) => None,
        ("https", Some(443)) => None,
        _ => port,
    };

    Ok(Url {
        scheme: scheme.to_string(),
        username,
        password,
        host: Some(host),
        port,
        path,
        query: query.map(|q| normalize_query(&q)),
        fragment,
    })
}

fn parse_file(rest: &str, query: Option<String>, fragment: Option<String>) -> Result<Url, UrlError> {
    let (authority, raw_path) = if let Some(after) = rest.strip_prefix("//") {
        match after.find('/') {
            Some(idx) => (&after[..idx], &after[idx..]),
            None => (after, ""),
        }
    } else {
        ("", rest)
    };

    let host = if authority.is_empty() { None } else { Some(parse_host(authority)?) };

    let path = if raw_path.is_empty() { "/".to_string() } else { normalize_path(raw_path)? };

    Ok(Url {
        scheme: "file".to_string(),
        username: String::new(),
        password: None,
        host,
        port: None,
        path,
        query: query.map(|q| normalize_query(&q)),
        fragment,
    })
}

fn parse_authority(authority: &str) -> Result<(String, Option<String>, String, Option<u16>), UrlError> {
    let (userinfo, host_port) = match authority.rfind('@') {
        Some(idx) => (Some(&authority[..idx]), &authority[idx + 1..]),
        None => (None, authority),
    };

    let (username, password) = match userinfo {
        Some(info) => match info.find(':') {
            Some(idx) => (info[..idx].to_string(), Some(info[idx + 1..].to_string())),
            None => (info.to_string(), None),
        },
        None => (String::new(), None),
    };

    let (host_raw, port_raw) = split_host_port(host_port)?;
    let host = parse_host(host_raw)?;
    let port = match port_raw {
        None | Some("") => None,
        Some(text) => {
            if !text.chars().all(|c| c.is_ascii_digit()) {
                return Err(UrlError::InvalidPort);
            }
            Some(text.parse::<u16>().map_err(|_| UrlError::InvalidPort)?)
        }
    };

    Ok((username, password, host, port))
}

fn split_host_port(host_port: &str) -> Result<(&str, Option<&str>), UrlError> {
    if host_port.starts_with('[') {
        let end = host_port.find(']').ok_or_else(|| UrlError::InvalidHost(host_port.to_string()))?;
        let host = &host_port[..=end];
        let rest = &host_port[end + 1..];
        if rest.is_empty() {
            return Ok((host, None));
        }
        let port = rest.strip_prefix(':').ok_or(UrlError::InvalidPort)?;
        return Ok((host, Some(port)));
    }
    match host_port.rfind(':') {
        Some(idx) => Ok((&host_port[..idx], Some(&host_port[idx + 1..]))),
        None => Ok((host_port, None)),
    }
}

fn parse_host(host: &str) -> Result<String, UrlError> {
    if host.is_empty() {
        return Err(UrlError::EmptyHost);
    }
    if let Some(inner) = host.strip_prefix('[') {
        let inner = inner.strip_suffix(']').ok_or_else(|| UrlError::InvalidHost(host.to_string()))?;
        let valid = !inner.is_empty() && inner.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.');
        if !valid {
            return Err(UrlError::InvalidHost(host.to_string()));
        }
        return Ok(format!("[{}]", inner.to_ascii_lowercase()));
    }

    if host.contains('%') {
        return Err(UrlError::InvalidHost(host.to_string()));
    }
    if host.chars().any(|c| !(c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_')) {
        return Err(UrlError::InvalidHost(host.to_string()));
    }
    if host.split('.').any(|label| label.len() > 63) {
        return Err(UrlError::InvalidHost(host.to_string()));
    }
    Ok(host.to_ascii_lowercase())
}

fn is_valid_scheme(scheme: &str) -> bool {
    let mut chars = scheme.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
}

fn trim_url(input: &str) -> &str {
    input.trim_matches(|c: char| c.is_ascii_whitespace())
}

fn split_fragment(input: &str) -> (&str, Option<String>) {
    match input.find('#') {
        Some(idx) => (&input[..idx], Some(input[idx + 1..].to_string())),
        None => (input, None),
    }
}

fn split_query(input: &str) -> (&str, Option<String>) {
    match input.find('?') {
        Some(idx) => (&input[..idx], Some(input[idx + 1..].to_string())),
        None => (input, None),
    }
}

fn normalize_query(query: &str) -> String {
    encode_component(query, QUERY_ALLOWED)
}

fn normalize_path(raw: &str) -> Result<String, UrlError> {
    let mut replaced = String::with_capacity(raw.len());
    for ch in raw.chars() {
        replaced.push(if ch == '\\' { '/' } else { ch });
    }
    let encoded = encode_path(&replaced)?;
    Ok(remove_dot_segments(&encoded))
}

/// Remove `.`/`..` segments (RFC 3986 §5.2.4) and guarantee a leading slash.
fn remove_dot_segments(path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    // A trailing slash (including one produced by `.` or `..`) must survive
    // normalisation: `/sub/` is a directory reference, `/sub` is not.
    let trailing_slash = path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    let mut out = String::with_capacity(path.len());
    for segment in &segments {
        out.push('/');
        out.push_str(segment);
    }
    if out.is_empty() || (trailing_slash && !out.ends_with('/')) {
        out.push('/');
    }
    out
}

const PATH_ALLOWED: &[u8] = b"-._~!$&'()*+,;=:@/";
const QUERY_ALLOWED: &[u8] = b"-._~!$&'()*+,;=:@/?";
const USERINFO_ALLOWED: &[u8] = b"-._~!$&'()*+,;=:";
const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn encode_path(path: &str) -> Result<String, UrlError> {
    Ok(encode_component(path, PATH_ALLOWED))
}

/// Percent-encode anything outside the allowed set; validate existing escapes.
fn encode_component(input: &str, allowed: &[u8]) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut idx = 0;
    while idx < bytes.len() {
        let byte = bytes[idx];
        if byte == b'%' {
            if idx + 2 < bytes.len() && bytes[idx + 1].is_ascii_hexdigit() && bytes[idx + 2].is_ascii_hexdigit() {
                out.push('%');
                out.push(bytes[idx + 1] as char);
                out.push(bytes[idx + 2] as char);
                idx += 3;
                continue;
            }
            out.push_str("%25");
            idx += 1;
            continue;
        }
        if byte.is_ascii_alphanumeric() || allowed.contains(&byte) {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
        idx += 1;
    }
    out
}

/// Decode `%XX` escapes as UTF-8.
pub fn percent_decode(input: &str) -> Result<String, UrlError> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        match bytes[idx] {
            b'%' => {
                if idx + 2 >= bytes.len() {
                    return Err(UrlError::InvalidPercentEncoding);
                }
                let hi = hex_value(bytes[idx + 1]).ok_or(UrlError::InvalidPercentEncoding)?;
                let lo = hex_value(bytes[idx + 2]).ok_or(UrlError::InvalidPercentEncoding)?;
                out.push((hi << 4) | lo);
                idx += 3;
            }
            byte => {
                out.push(byte);
                idx += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| UrlError::InvalidUtf8)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_https() {
        let url = Url::parse("HTTPS://Example.COM/Path?q=1#frag").unwrap();
        assert_eq!(url.scheme(), "https");
        assert_eq!(url.host(), Some("example.com"));
        assert_eq!(url.port(), None);
        assert_eq!(url.port_or_default(), Some(443));
        assert_eq!(url.path(), "/Path");
        assert_eq!(url.query(), Some("q=1"));
        assert_eq!(url.fragment(), Some("frag"));
        assert_eq!(url.to_string(), "https://example.com/Path?q=1#frag");
    }

    #[test]
    fn elides_default_ports() {
        let url = Url::parse("http://example.com:80/").unwrap();
        assert_eq!(url.port(), None);
        assert_eq!(url.to_string(), "http://example.com/");

        let url = Url::parse("https://example.com:8443/x").unwrap();
        assert_eq!(url.port_or_default(), Some(8443));
        assert_eq!(url.to_string(), "https://example.com:8443/x");
    }

    #[test]
    fn normalises_dot_segments() {
        let url = Url::parse("https://example.com/a/./b/../c/").unwrap();
        assert_eq!(url.path(), "/a/c/");
        let url = Url::parse("https://example.com/../../x").unwrap();
        assert_eq!(url.path(), "/x");
    }

    #[test]
    fn percent_encodes_path_and_query() {
        let url = Url::parse("https://example.com/a b/\u{00e9}?q=a b").unwrap();
        assert_eq!(url.path(), "/a%20b/%C3%A9");
        assert_eq!(url.query(), Some("q=a%20b"));
        assert_eq!(url.to_string(), "https://example.com/a%20b/%C3%A9?q=a%20b");
    }

    #[test]
    fn rejects_unsafe_or_unsupported_input() {
        assert_eq!(Url::parse(""), Err(UrlError::Empty));
        assert_eq!(Url::parse("example.com"), Err(UrlError::MissingScheme));
        assert!(matches!(Url::parse("javascript:alert(1)"), Err(UrlError::UnsupportedScheme(_))));
        assert!(matches!(Url::parse("data:text/html,hi"), Err(UrlError::UnsupportedScheme(_))));
        assert_eq!(Url::parse("http://exa\nmple.com/"), Err(UrlError::InvalidCharacter('\n')));
        assert!(matches!(Url::parse("http://example.com:99999/"), Err(UrlError::InvalidPort)));
        assert!(matches!(Url::parse("http://exa mple.com/"), Err(UrlError::InvalidHost(_))));
    }

    #[test]
    fn supports_ipv6_literals() {
        let url = Url::parse("http://[::1]:8080/x").unwrap();
        assert_eq!(url.host(), Some("[::1]"));
        assert_eq!(url.port(), Some(8080));
        assert_eq!(url.to_string(), "http://[::1]:8080/x");
    }

    #[test]
    fn resolves_relative_references() {
        let base = Url::parse("https://example.com/a/b/c?x=1#top").unwrap();

        assert_eq!(base.resolve("d").unwrap().to_string(), "https://example.com/a/b/d");
        assert_eq!(base.resolve("../d").unwrap().to_string(), "https://example.com/a/d");
        assert_eq!(base.resolve("./d").unwrap().to_string(), "https://example.com/a/b/d");
        assert_eq!(base.resolve("/x").unwrap().to_string(), "https://example.com/x");
        assert_eq!(base.resolve("//other.org/y").unwrap().to_string(), "https://other.org/y");
        assert_eq!(base.resolve("?q=2").unwrap().to_string(), "https://example.com/a/b/c?q=2");
        assert_eq!(base.resolve("#frag").unwrap().to_string(), "https://example.com/a/b/c?x=1#frag");
        assert_eq!(base.resolve("").unwrap().to_string(), "https://example.com/a/b/c?x=1");
    }

    #[test]
    fn relative_resolution_rejects_javascript() {
        let base = Url::parse("https://example.com/").unwrap();
        assert!(base.resolve("javascript:alert(1)").is_err());
    }

    #[test]
    fn file_urls_round_trip() {
        let url = Url::from_file_path_string("C:\\pages\\hello world.html").unwrap();
        assert_eq!(url.to_string(), "file:///C:/pages/hello%20world.html");
        assert_eq!(url.file_path_string().unwrap(), "/C:/pages/hello world.html");

        let unix = Url::parse("file:///home/user/a.html").unwrap();
        assert_eq!(unix.file_path_string().unwrap(), "/home/user/a.html");

        let remote = Url::parse("file://evil.example.com/x").unwrap();
        assert!(matches!(remote.file_path_string(), Err(UrlError::InvalidFileHost(_))));
    }

    #[test]
    fn percent_decode_is_strict() {
        assert_eq!(percent_decode("a%20b").unwrap(), "a b");
        assert_eq!(percent_decode("100%25").unwrap(), "100%");
        assert!(percent_decode("bad%2").is_err());
        assert!(percent_decode("bad%zz").is_err());
        assert!(percent_decode("%FF").is_err());
    }

    #[test]
    fn username_and_password_serialise() {
        let url = Url::parse("https://user:pass@example.com/").unwrap();
        assert_eq!(url.username(), "user");
        assert_eq!(url.password(), Some("pass"));
        assert_eq!(url.to_string(), "https://user:pass@example.com/");
    }

    #[test]
    fn display_never_panics_for_parsed_urls() {
        for input in ["http://a/", "https://[::1]/", "file:///C:/x", "https://example.com/?", "https://example.com/#"] {
            let url = Url::parse(input).unwrap();
            assert!(!url.to_string().is_empty());
        }
    }
}
