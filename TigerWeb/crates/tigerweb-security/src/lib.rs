//! # tigerweb-security
//!
//! Policy types for handling untrusted web content.
//!
//! This crate is intentionally small: it does not implement the browser
//! sandbox, CSP or cookie rules. It provides the decisions the engine makes
//! *today* (which URLs may be loaded, which origins exist, which limits apply)
//! plus the structured security errors that every layer reports. The design
//! for origin isolation, CSP, cookies and process sandboxing lives in
//! `docs/security.md`.
//!
//! Rust's memory safety is a starting point, not a security guarantee: this
//! engine still has to bound parsing, validate URLs and refuse to execute
//! untrusted code, and it does not claim to be audited.

use std::fmt;

use tigerweb_core::{LimitExceeded, ResourceLimits};
use tigerweb_url::Url;

/// Explicit security failures, never stringly-typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecurityError {
    /// The URL scheme is not permitted by policy.
    DisallowedScheme(String),
    /// `file:` URLs are disabled.
    FileUrlDisallowed,
    /// Loopback destinations are disabled (SSRF-style protection).
    LoopbackDisallowed(String),
    /// Private/link-local destinations are disabled.
    PrivateNetworkDisallowed(String),
    /// Plain HTTP is disabled by policy.
    InsecureHttpDisallowed,
    /// A structural limit was hit.
    Limit(LimitExceeded),
    /// The URL failed validation.
    InvalidUrl(String),
}

impl fmt::Display for SecurityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecurityError::DisallowedScheme(scheme) => {
                write!(f, "scheme '{scheme}' is not permitted by security policy")
            }
            SecurityError::FileUrlDisallowed => {
                write!(f, "local file access is disabled by security policy")
            }
            SecurityError::LoopbackDisallowed(host) => {
                write!(f, "loopback host '{host}' is blocked by security policy")
            }
            SecurityError::PrivateNetworkDisallowed(host) => {
                write!(f, "private network host '{host}' is blocked by security policy")
            }
            SecurityError::InsecureHttpDisallowed => {
                write!(f, "plain HTTP is disabled by security policy")
            }
            SecurityError::Limit(err) => write!(f, "security limit: {err}"),
            SecurityError::InvalidUrl(detail) => write!(f, "invalid URL: {detail}"),
        }
    }
}

impl std::error::Error for SecurityError {}

impl From<LimitExceeded> for SecurityError {
    fn from(value: LimitExceeded) -> Self {
        SecurityError::Limit(value)
    }
}

/// The security posture used for a browsing session.
///
/// The default (strict) posture is intended for public web content: only
/// HTTP(S), no local files, no loopback or private-network destinations.
/// `host_development` relaxes only the destination checks, never the size,
/// depth or redirect limits, and is explicitly labelled as a development
/// posture in the UI/diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    pub limits: ResourceLimits,
    pub allow_file_urls: bool,
    pub allow_loopback_hosts: bool,
    pub allow_private_network: bool,
    pub allow_insecure_http: bool,
}

impl Policy {
    /// Strict browsing policy for untrusted public content.
    pub fn strict() -> Self {
        Policy {
            limits: ResourceLimits::strict(),
            allow_file_urls: false,
            allow_loopback_hosts: false,
            allow_private_network: false,
            allow_insecure_http: true,
        }
    }

    /// Policy for local development and the bundled demonstration pages.
    ///
    /// Allowing loopback/private destinations and local files makes the
    /// browser reachable from hostile pages, so it must not ship as a default
    /// in a networked build.
    pub fn host_development() -> Self {
        Policy {
            limits: ResourceLimits::strict(),
            allow_file_urls: true,
            allow_loopback_hosts: true,
            allow_private_network: true,
            allow_insecure_http: true,
        }
    }

    /// Check a URL before any connection or filesystem access happens.
    pub fn check_url(&self, url: &Url) -> Result<(), SecurityError> {
        if url.to_string().len() > self.limits.max_url_length {
            return Err(SecurityError::Limit(LimitExceeded::new(
                tigerweb_core::LimitKind::UrlLength,
                self.limits.max_url_length,
                url.to_string().len(),
            )));
        }

        match url.scheme() {
            "https" => {}
            "http" => {
                if !self.allow_insecure_http {
                    return Err(SecurityError::InsecureHttpDisallowed);
                }
            }
            "file" => {
                if !self.allow_file_urls {
                    return Err(SecurityError::FileUrlDisallowed);
                }
                return Ok(());
            }
            other => return Err(SecurityError::DisallowedScheme(other.to_string())),
        }

        let host = url.host().ok_or_else(|| SecurityError::InvalidUrl("missing host".to_string()))?;

        if is_loopback_host(host) && !self.allow_loopback_hosts {
            return Err(SecurityError::LoopbackDisallowed(host.to_string()));
        }
        if is_private_host(host) && !self.allow_private_network {
            return Err(SecurityError::PrivateNetworkDisallowed(host.to_string()));
        }
        Ok(())
    }
}

impl Default for Policy {
    fn default() -> Self {
        Policy::strict()
    }
}

/// An origin, per the HTML/URL origin model we implement today.
///
/// `file:` and hostless URLs are opaque origins and are never same-origin with
/// anything (including another file URL), matching the conservative reading of
/// the spec.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    Tuple { scheme: String, host: String, port: u16 },
    Opaque,
}

impl Origin {
    pub fn from_url(url: &Url) -> Origin {
        match (url.scheme(), url.host(), url.port_or_default()) {
            ("http" | "https", Some(host), Some(port)) => Origin::Tuple { scheme: url.scheme().to_string(), host: host.to_string(), port },
            _ => Origin::Opaque,
        }
    }

    pub fn is_opaque(&self) -> bool {
        matches!(self, Origin::Opaque)
    }

    pub fn same_origin(&self, other: &Origin) -> bool {
        match (self, other) {
            (Origin::Tuple { scheme: s1, host: h1, port: p1 }, Origin::Tuple { scheme: s2, host: h2, port: p2 }) => {
                s1 == s2 && h1 == h2 && p1 == p2
            }
            _ => false,
        }
    }

    pub fn serialization(&self) -> String {
        match self {
            Origin::Tuple { scheme, host, port } => format!("{scheme}://{host}:{port}"),
            Origin::Opaque => "null".to_string(),
        }
    }
}

/// True for loopback literals and `.localhost` names.
pub fn is_loopback_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.eq_ignore_ascii_case("localhost") || host.ends_with(".localhost") {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(addr) => addr.is_loopback(),
        Err(_) => false,
    }
}

/// True for RFC 1918, link-local and unique-local addresses.
///
/// Link-local metadata addresses (169.254.169.254) are included, which is the
/// important cloud-credential case.
pub fn is_private_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_private() || ip.is_link_local() || ip.is_broadcast() || ip.is_unspecified(),
        Ok(std::net::IpAddr::V6(ip)) => {
            let segments = ip.segments();
            ip.is_loopback()
                || ip.is_unspecified()
                || (segments[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
                || (segments[0] & 0xffc0) == 0xfe80 // fe80::/10 link local
        }
        Err(_) => false,
    }
}

/// Redact userinfo and fragments before a URL is logged or shown in errors.
pub fn redact_url(url: &Url) -> String {
    let mut out = String::new();
    out.push_str(url.scheme());
    out.push(':');
    if url.scheme() == "file" {
        out.push_str("//");
        if let Some(host) = url.host() {
            out.push_str(host);
        }
    } else if let Some(host) = url.host() {
        out.push_str("//");
        if !url.username().is_empty() {
            out.push_str("***@");
        }
        out.push_str(host);
        if let Some(port) = url.port() {
            out.push(':');
            out.push_str(&port.to_string());
        }
    }
    out.push_str(url.path());
    if let Some(query) = url.query() {
        out.push('?');
        out.push_str(query);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(input: &str) -> Url {
        Url::parse(input).unwrap()
    }

    #[test]
    fn strict_policy_allows_public_https() {
        let policy = Policy::strict();
        assert!(policy.check_url(&url("https://example.com/")).is_ok());
        assert!(policy.check_url(&url("http://example.com/")).is_ok());
    }

    #[test]
    fn strict_policy_blocks_local_destinations() {
        let policy = Policy::strict();
        assert_eq!(policy.check_url(&url("file:///C:/secret.txt")), Err(SecurityError::FileUrlDisallowed));
        assert!(matches!(policy.check_url(&url("http://localhost:8000/")), Err(SecurityError::LoopbackDisallowed(_))));
        assert!(matches!(policy.check_url(&url("http://127.0.0.1/")), Err(SecurityError::LoopbackDisallowed(_))));
        assert!(matches!(policy.check_url(&url("http://192.168.1.1/")), Err(SecurityError::PrivateNetworkDisallowed(_))));
        assert!(matches!(policy.check_url(&url("http://[::1]/")), Err(SecurityError::LoopbackDisallowed(_))));
    }

    #[test]
    fn development_policy_allows_local_content() {
        let policy = Policy::host_development();
        assert!(policy.check_url(&url("file:///C:/pages/index.html")).is_ok());
        assert!(policy.check_url(&url("http://127.0.0.1:8080/")).is_ok());
    }

    #[test]
    fn private_ranges_are_detected() {
        for host in ["10.0.0.1", "172.16.5.4", "192.168.0.1", "169.254.169.254", "fd00::1"] {
            assert!(is_private_host(host), "{host} should be private");
        }
        for host in ["8.8.8.8", "example.com", "172.32.0.1"] {
            assert!(!is_private_host(host), "{host} should be public");
        }
    }

    #[test]
    fn origins_follow_scheme_host_port() {
        let a = Origin::from_url(&url("https://example.com:443/a"));
        let b = Origin::from_url(&url("https://example.com/b"));
        let c = Origin::from_url(&url("http://example.com/b"));
        assert!(a.same_origin(&b));
        assert!(!a.same_origin(&c));
        assert_eq!(a.serialization(), "https://example.com:443");

        let file = Origin::from_url(&url("file:///C:/x"));
        assert!(file.is_opaque());
        assert!(!file.same_origin(&file));
    }

    #[test]
    fn redaction_removes_credentials_and_fragment() {
        let redacted = redact_url(&url("https://user:pass@example.com/a?b=1#secret"));
        assert!(!redacted.contains("user"));
        assert!(!redacted.contains("pass"));
        assert!(!redacted.contains("secret"));
        assert!(redacted.contains("example.com/a"));
    }
}
