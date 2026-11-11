//! # tigerweb-url
//!
//! A small, dependency-free URL parser and reference resolver.
//!
//! ## Scope
//!
//! Supported schemes: `http`, `https` and `file`. The parser implements the
//! parts of RFC 3986 that matter to a browser: scheme normalisation, authority
//! parsing, IPv6 literals, default-port elision, path percent-encoding and dot
//! segment removal, query/fragment splitting and relative reference merging.
//!
//! Deliberate gaps (documented rather than silently mis-parsed):
//! * Internationalised domain names are rejected; there is no IDNA/punycode
//!   layer yet.
//! * `data:`, `blob:`, `about:` and custom schemes are not accepted, so the
//!   net layer can never be tricked into opening a non-network scheme.
//! * Percent-encoded host names are rejected (WHATWG forbids them anyway for
//!   special schemes except as IDNA input).
//!
//! All operations are total: invalid input returns a [`UrlError`], never a
//! panic.

mod url;

pub use url::{percent_decode, Url, UrlError, MAX_SUPPORTED_URL_LENGTH};
