//! The browser's origin model.
//!
//! An origin is a `(scheme, host, port)` tuple, with the scheme and host
//! lowercased and the scheme's default port normalized away, so
//! `HTTP://Example.com:80` and `http://example.com` are the same origin and
//! `http://example.com:8080` is not. `file:` and `about:` documents get an
//! opaque origin: it never matches another origin (not even another opaque
//! one) and can never be named by an `Access-Control-Allow-Origin` header.
//!
//! The model is consulted by the script fetch/XHR policy (`cors.rs`), by Web
//! Storage keying, and when a document installs its origin at parse time. The
//! content process itself never decides an origin; it only sends a request, and
//! the browser process answers with the document's fixed origin.

use alloc::format;
use alloc::string::String;

use super::url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A network origin. All three components participate in equality.
    Tuple { scheme: String, host: String, port: u16 },
    /// A unique, never-matching origin. `id` exists only so two local documents
    /// can be given separate storage buckets; it is never sent to a server.
    Opaque(u64),
}

impl Origin {
    /// The origin of `url`. Only `http` and `https` are tuple origins; every
    /// other scheme (`file`, `about`) is opaque. `opaque_id` must be stable for
    /// the lifetime of one document.
    pub fn of(url: &Url, opaque_id: u64) -> Origin {
        match url.scheme.as_str() {
            "http" | "https" => Origin::Tuple { scheme: url.scheme.clone(), host: url.host.clone(), port: url.port },
            _ => Origin::Opaque(opaque_id),
        }
    }

    /// The `Origin` header value and the `Access-Control-Allow-Origin`
    /// comparison form. An opaque origin serializes as `null`, as the Fetch
    /// standard specifies.
    pub fn serialize(&self) -> String {
        match self {
            Origin::Tuple { scheme, host, port } => {
                let default = if scheme == "https" { 443 } else { 80 };
                if *port == default { format!("{scheme}://{host}") } else { format!("{scheme}://{host}:{port}") }
            }
            Origin::Opaque(_) => String::from("null"),
        }
    }

    /// The key Web Storage is partitioned by. Opaque documents get their own
    /// bucket and are never persisted in the profile.
    pub fn key(&self) -> String {
        match self {
            Origin::Tuple { .. } => self.serialize(),
            Origin::Opaque(id) => format!("null#{id}"),
        }
    }

    pub fn is_opaque(&self) -> bool {
        matches!(self, Origin::Opaque(_))
    }

    /// Whether two documents share an origin. An opaque origin shares with
    /// nothing, including another opaque origin.
    pub fn same_origin(&self, other: &Origin) -> bool {
        match (self, other) {
            (Origin::Tuple { scheme, host, port }, Origin::Tuple { scheme: other_scheme, host: other_host, port: other_port }) => {
                scheme.eq_ignore_ascii_case(other_scheme) && host.eq_ignore_ascii_case(other_host) && port == other_port
            }
            _ => false,
        }
    }

    /// Whether `value` from `Access-Control-Allow-Origin` names this origin.
    /// The value is parsed rather than string-compared, so a server that echoes
    /// `HTTP://Example.com:80` still matches `http://example.com`. A comma list
    /// or a value with a path is not one origin and is refused.
    pub fn matches_allow_origin(&self, value: &str) -> bool {
        if self.is_opaque() {
            return false;
        }
        let value = value.trim();
        if value.is_empty() || value.contains(',') || value.contains(char::is_whitespace) {
            return false;
        }
        if value == self.serialize() {
            return true;
        }
        let Some(url) = Url::parse(value) else { return false };
        if url.fragment.is_some() || url.path != "/" {
            return false;
        }
        self.same_origin(&Origin::of(&url, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(text: &str) -> Origin {
        Origin::of(&Url::parse(text).expect("url"), 7)
    }

    #[test]
    fn same_origin_requires_scheme_host_and_port() {
        assert!(origin("http://example.com/a").same_origin(&origin("http://example.com/b?q=1")));
        assert!(!origin("http://example.com/").same_origin(&origin("https://example.com/")));
        assert!(!origin("http://example.com/").same_origin(&origin("http://other.com/")));
        assert!(!origin("http://example.com/").same_origin(&origin("http://example.com:8080/")));
    }

    #[test]
    fn default_ports_and_case_normalize() {
        assert_eq!(origin("HTTP://Example.COM:80/x").serialize(), "http://example.com");
        assert_eq!(origin("https://example.com:443/").serialize(), "https://example.com");
        assert_eq!(origin("http://example.com:8080/").serialize(), "http://example.com:8080");
        assert!(origin("http://EXAMPLE.com:80/").same_origin(&origin("http://example.com/")));
        assert!(origin("https://example.com:443/").same_origin(&origin("https://example.com/")));
        assert!(!origin("https://example.com:80/").same_origin(&origin("https://example.com/")));
        assert!(!origin("http://example.com:443/").same_origin(&origin("http://example.com/")));
    }

    #[test]
    fn allow_origin_matching_is_strict_but_parses_echoes() {
        let site = origin("http://example.com/");
        assert!(site.matches_allow_origin("http://example.com"));
        assert!(site.matches_allow_origin("HTTP://Example.com:80"));
        assert!(!site.matches_allow_origin("http://example.com:8080"));
        assert!(!site.matches_allow_origin("https://example.com"));
        assert!(!site.matches_allow_origin("http://example.com, http://evil.example"));
        assert!(!site.matches_allow_origin("http://example.com/path"));
        assert!(!site.matches_allow_origin("null"));
        assert!(!site.matches_allow_origin(""));
    }

    #[test]
    fn local_documents_are_opaque_and_never_match() {
        let doc = |text: &str, id: u64| Origin::of(&Url::parse(text).expect("url"), id);
        let a = doc("file:///home/a.html", 1);
        let b = doc("file:///home/b.html", 2);
        let about = doc("about:home", 3);
        assert!(a.is_opaque() && b.is_opaque() && about.is_opaque());
        // Even the same document never compares same-origin: an opaque origin
        // shares with nothing, which is what keeps local pages unreadable.
        assert!(!a.same_origin(&a));
        assert!(!a.same_origin(&b));
        assert_eq!(a.serialize(), "null");
        assert_ne!(a.key(), b.key());
        assert_eq!(a.key(), doc("file:///home/a.html", 1).key());
        assert!(!a.matches_allow_origin("null"));
        assert!(!a.matches_allow_origin("*"));
    }

    #[test]
    fn storage_keys_are_origin_scoped() {
        assert_eq!(origin("http://example.com/x").key(), "http://example.com");
        assert_ne!(origin("http://example.com/").key(), origin("http://example.com:81/").key());
        assert_ne!(origin("http://example.com/").key(), origin("https://example.com/").key());
    }
}
