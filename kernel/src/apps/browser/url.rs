//! URLs for the browser: parsing, resolution of relative references and form
//! encoding. Only the schemes the browser can load are accepted.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    /// `http`, `https`, `file` or `about`.
    pub scheme: String,
    pub host: String,
    pub port: u16,
    /// Path and query, always starting with `/` (for `about`, the page name).
    pub path: String,
    pub fragment: Option<String>,
}

fn has_controls(text: &str) -> bool {
    text.chars().any(char::is_control)
}

impl Url {
    pub fn parse(text: &str) -> Option<Url> {
        let text = text.trim();
        let (text, fragment) = match text.split_once('#') {
            Some((head, frag)) => (head, Some(String::from(frag))),
            None => (text, None),
        };
        if let Some(rest) = text.strip_prefix("about:") {
            return Some(Url { scheme: "about".into(), host: String::new(), port: 0, path: String::from(rest), fragment });
        }
        if let Some(rest) = text.strip_prefix("file://") {
            let path = if rest.starts_with('/') { String::from(rest) } else { format!("/{rest}") };
            if has_controls(&path) {
                return None;
            }
            return Some(Url { scheme: "file".into(), host: String::new(), port: 0, path, fragment });
        }
        let (scheme, rest) = text.split_once("://")?;
        let scheme = scheme.to_ascii_lowercase();
        let default_port = match scheme.as_str() {
            "http" => 80,
            "https" => 443,
            _ => return None,
        };
        let (authority, path) = match rest.find(['/', '?']) {
            Some(at) => (&rest[..at], &rest[at..]),
            None => (rest, "/"),
        };
        let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => (host, port.parse().ok()?),
            _ => (authority, default_port),
        };
        // Control characters in a host or path would end up verbatim in the
        // request line and headers. Reject them instead of allowing CR/LF
        // request injection from a page-controlled link.
        if host.is_empty() || host.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
            return None;
        }
        let path = if path.starts_with('?') { format!("/{path}") } else { String::from(path) };
        if has_controls(&path) {
            return None;
        }
        Some(Url { scheme, host: host.to_ascii_lowercase(), port, path, fragment })
    }

    fn default_port(&self) -> u16 {
        if self.scheme == "https" { 443 } else { 80 }
    }

    /// The address as text, without the fragment.
    pub fn without_fragment(&self) -> String {
        match self.scheme.as_str() {
            "about" => format!("about:{}", self.path),
            "file" => format!("file://{}", self.path),
            _ => {
                if self.port == self.default_port() {
                    format!("{}://{}{}", self.scheme, self.host, self.path)
                } else {
                    format!("{}://{}:{}{}", self.scheme, self.host, self.port, self.path)
                }
            }
        }
    }

    pub fn to_text(&self) -> String {
        match &self.fragment {
            Some(fragment) => format!("{}#{fragment}", self.without_fragment()),
            None => self.without_fragment(),
        }
    }

    /// The value of the `Host` header.
    pub fn host_header(&self) -> String {
        if self.port == self.default_port() { self.host.clone() } else { format!("{}:{}", self.host, self.port) }
    }

    /// The path without the query.
    pub fn path_only(&self) -> &str {
        self.path.split('?').next().unwrap_or("/")
    }

    /// Resolves `reference` (an `href`, `src` or `action`) against this URL.
    pub fn join(&self, reference: &str) -> Option<Url> {
        let reference = reference.trim();
        if reference.is_empty() {
            return Some(self.clone());
        }
        if reference.starts_with("about:") || reference.starts_with("file://") || reference.contains("://") {
            return Url::parse(reference);
        }
        if let Some(rest) = reference.strip_prefix("//") {
            return Url::parse(&format!("{}://{rest}", self.scheme));
        }
        if let Some(frag) = reference.strip_prefix('#') {
            let mut url = self.clone();
            url.fragment = Some(String::from(frag));
            return Some(url);
        }
        if reference.contains(':') && reference.split(':').next().is_some_and(|s| s.bytes().all(|b| b.is_ascii_alphabetic())) {
            return None; // mailto:, javascript:, data: and the like
        }
        let (reference, fragment) = match reference.split_once('#') {
            Some((head, frag)) => (head, Some(String::from(frag))),
            None => (reference, None),
        };
        let path = if reference.starts_with('?') {
            format!("{}{reference}", self.path_only())
        } else if reference.starts_with('/') {
            String::from(reference)
        } else {
            let base = self.path_only();
            let dir = &base[..base.rfind('/').map_or(0, |i| i + 1)];
            format!("{dir}{reference}")
        };
        if has_controls(&path) {
            return None;
        }
        let mut url = self.clone();
        url.path = remove_dot_segments(&path);
        url.fragment = fragment;
        Some(url)
    }
}

/// Collapses `.` and `..` segments of the path part (the query is kept as is).
fn remove_dot_segments(path: &str) -> String {
    let (path, query) = match path.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path, None),
    };
    let mut out: Vec<&str> = Vec::new();
    let trailing = path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    let mut result = String::from("/");
    result.push_str(&out.join("/"));
    if trailing && !out.is_empty() {
        result.push('/');
    }
    if let Some(query) = query {
        result.push('?');
        result.push_str(query);
    }
    result
}

/// `application/x-www-form-urlencoded` encoding of one value.
pub fn form_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => out.push(byte as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// What the address bar means by `text`: a full URL, or a host that gets `http://`.
pub fn from_address_bar(text: &str) -> Option<Url> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.starts_with("about:") || text.starts_with("file://") || text.contains("://") {
        return Url::parse(text);
    }
    Url::parse(&format!("http://{text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints() {
        let url = Url::parse("HTTP://Example.com:8080/a/b?q=1#top").expect("url");
        assert_eq!((url.host.as_str(), url.port, url.path.as_str()), ("example.com", 8080, "/a/b?q=1"));
        assert_eq!(url.fragment.as_deref(), Some("top"));
        assert_eq!(url.to_text(), "http://example.com:8080/a/b?q=1#top");
        assert_eq!(Url::parse("http://h").expect("url").path, "/");
        assert_eq!(Url::parse("http://h?x=1").expect("url").path, "/?x=1");
        assert!(Url::parse("ftp://h/").is_none());
        assert!(Url::parse("http://").is_none());
    }

    #[test]
    fn resolves_relative_references() {
        let base = Url::parse("http://h/a/b/c.html?x=1").expect("url");
        assert_eq!(base.join("d.html").expect("j").to_text(), "http://h/a/b/d.html");
        assert_eq!(base.join("../d").expect("j").to_text(), "http://h/a/d");
        assert_eq!(base.join("/z").expect("j").to_text(), "http://h/z");
        assert_eq!(base.join("?y=2").expect("j").to_text(), "http://h/a/b/c.html?y=2");
        assert_eq!(base.join("#s").expect("j").to_text(), "http://h/a/b/c.html?x=1#s");
        assert_eq!(base.join("//o/p").expect("j").to_text(), "http://o/p");
        assert_eq!(base.join("https://s/").expect("j").scheme, "https");
        assert!(base.join("javascript:alert(1)").is_none());
        assert!(base.join("mailto:a@b").is_none());
        assert_eq!(base.join("./../../../x").expect("j").to_text(), "http://h/x");
    }

    #[test]
    fn rejects_control_characters_in_request_targets() {
        assert!(Url::parse("http://h/a\r\nInjected: yes").is_none());
        assert!(Url::parse("http://h\u{0}/x").is_none());
        let base = Url::parse("http://h/a").expect("url");
        assert!(base.join("/x\r\nInjected: yes").is_none());
        assert!(Url::parse("file:///tmp/a\r\nb").is_none());
    }

    #[test]
    fn encodes_forms() {
        assert_eq!(form_encode("a b&c=d/é"), "a+b%26c%3Dd%2F%C3%A9");
    }

    #[test]
    fn address_bar_adds_a_scheme() {
        assert_eq!(from_address_bar("example.com/x").expect("u").to_text(), "http://example.com/x");
        assert_eq!(from_address_bar("about:home").expect("u").scheme, "about");
        assert!(from_address_bar("  ").is_none());
    }
}
