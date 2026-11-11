//! # tigerweb-net
//!
//! HTTP/1.1 client foundation for TigerWeb.
//!
//! ## Implemented
//!
//! * `GET` requests over cleartext TCP and TLS (rustls + webpki-roots).
//! * Strict HTTP response parsing: status line, headers, `Content-Length`,
//!   chunked transfer encoding and trailer consumption.
//! * Bounded header/body sizes, bounded chunk lines, timeouts and a bounded
//!   redirect loop with relative `Location` resolution.
//! * Certificate-chain and hostname verification through rustls defaults; TLS
//!   verification cannot be disabled through this API.
//! * A `Transport` trait so a TigerOS TCP/TLS stack can replace the host
//!   implementation.
//!
//! ## Not implemented (0.1)
//!
//! * No HTTP/2, HTTP/3, connection reuse (requests use `Connection: close`),
//!   cookies, authentication, proxies, caching or content compression.
//! * No DNS-over-HTTPS or DNS timeouts beyond the OS resolver.
//! * No response charset decoding: the engine decodes bodies as UTF-8 lossily.
//! * `fetch_async` is a host-adapter convenience that uses a thread; TigerOS
//!   should provide the equivalent through its task system.

mod client;
mod http;
mod transport;

use std::fmt;

use tigerweb_core::LimitExceeded;
use tigerweb_security::SecurityError;
use tigerweb_url::UrlError;

pub use client::{fetch_async, HttpClient};
pub use http::{parse_content_type, ContentType, Response};
pub use transport::{Connection, StdTransport, Transport};

/// Network failures, explicit and typed.
#[derive(Debug)]
pub enum NetError {
    Url(UrlError),
    Security(SecurityError),
    Io(std::io::Error),
    /// TLS setup or handshake failure.
    Tls(String),
    /// Built without the `tls` feature.
    TlsUnavailable,
    /// No TCP address could be reached.
    Connect(String),
    /// Connect/read/write timeout.
    Timeout,
    /// Malformed HTTP response.
    InvalidResponse(String),
    /// A structural resource limit was exceeded.
    Limit(LimitExceeded),
    /// Redirect chain exceeded the configured maximum.
    TooManyRedirects(usize),
    /// The client cannot handle this scheme (e.g. `file:`).
    UnsupportedScheme(String),
    /// A network URL without a host.
    MissingHost,
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NetError::Url(err) => write!(f, "invalid URL: {err}"),
            NetError::Security(err) => write!(f, "blocked by security policy: {err}"),
            NetError::Io(err) => write!(f, "network I/O error: {err}"),
            NetError::Tls(detail) => write!(f, "TLS error: {detail}"),
            NetError::TlsUnavailable => write!(f, "TLS support is not compiled in"),
            NetError::Connect(detail) => write!(f, "connection failed: {detail}"),
            NetError::Timeout => write!(f, "network operation timed out"),
            NetError::InvalidResponse(detail) => write!(f, "invalid HTTP response: {detail}"),
            NetError::Limit(err) => write!(f, "network limit: {err}"),
            NetError::TooManyRedirects(limit) => {
                write!(f, "too many redirects (limit {limit})")
            }
            NetError::UnsupportedScheme(scheme) => {
                write!(f, "scheme '{scheme}' is not supported by the network client")
            }
            NetError::MissingHost => write!(f, "URL has no host"),
        }
    }
}

impl std::error::Error for NetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            NetError::Url(err) => Some(err),
            NetError::Security(err) => Some(err),
            NetError::Io(err) => Some(err),
            NetError::Limit(err) => Some(err),
            _ => None,
        }
    }
}

impl From<UrlError> for NetError {
    fn from(value: UrlError) -> Self {
        NetError::Url(value)
    }
}

impl From<SecurityError> for NetError {
    fn from(value: SecurityError) -> Self {
        NetError::Security(value)
    }
}

impl From<LimitExceeded> for NetError {
    fn from(value: LimitExceeded) -> Self {
        NetError::Limit(value)
    }
}

impl From<std::io::Error> for NetError {
    fn from(value: std::io::Error) -> Self {
        match value.kind() {
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => NetError::Timeout,
            _ => NetError::Io(value),
        }
    }
}
