//! Cross-origin request policy for script-originated `fetch` and XHR.
//!
//! The policy denies by default. A same-origin request needs no grant. A
//! cross-origin request carries the document's `Origin` and is only readable by
//! the page when the response names that origin exactly in
//! `Access-Control-Allow-Origin` (or `*` when credentials are not included).
//! Credentialed requests additionally require
//! `Access-Control-Allow-Credentials: true` and may not use `*`. Requests whose
//! method or headers are not CORS-safelisted are preceded by a real
//! `OPTIONS` preflight that must allow the method and every non-safelisted
//! header before the actual request is sent.
//!
//! The checks run in the browser process on the parsed response head, before a
//! single status byte, header or body chunk is written to the content process,
//! so a refused response cannot leak its body or headers to the page.

use alloc::string::String;
use alloc::vec::Vec;

use super::http::ResponseHead;
use super::origin::Origin;

/// How cookies and TLS client state may accompany a request. Mirrors the
/// `RequestCredentials` values the driver accepts; anything unknown is treated
/// as `same-origin`, the safest default that still matches the web platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Credentials {
    Omit,
    SameOrigin,
    Include,
}

impl Credentials {
    pub fn parse(text: &str) -> Credentials {
        match text.trim().to_ascii_lowercase().as_str() {
            "omit" => Credentials::Omit,
            "include" => Credentials::Include,
            _ => Credentials::SameOrigin,
        }
    }

    /// Whether the request may carry this origin's cookies. Same-origin
    /// requests send them unless credentials are omitted; cross-origin requests
    /// only when the page asked for `include`.
    pub fn sends_cookies(self, same_origin: bool) -> bool {
        if same_origin { !matches!(self, Credentials::Omit) } else { matches!(self, Credentials::Include) }
    }

    /// Whether the response must prove `Access-Control-Allow-Credentials`.
    /// Takes the cross-origin flag itself: the earlier `same_origin` spelling
    /// invited (and briefly shipped) an inverted call that silently disabled the
    /// credential requirement.
    pub fn needs_allow_credentials(self, cross_origin: bool) -> bool {
        cross_origin && matches!(self, Credentials::Include)
    }
}

/// Whether a method needs no preflight.
pub fn is_safelisted_method(method: &str) -> bool {
    matches!(method, "GET" | "HEAD" | "POST")
}

/// Whether one request header is CORS-safelisted. `Content-Type` is only
/// safelisted for the three form encodings; `Range` only for a single byte
/// range. Everything else (including every `X-` header) needs a preflight.
pub fn is_safelisted_header(name: &str, value: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "accept" | "accept-language" | "content-language" => true,
        "content-type" => {
            let essence = value.split(';').next().unwrap_or("").trim();
            essence.eq_ignore_ascii_case("application/x-www-form-urlencoded")
                || essence.eq_ignore_ascii_case("multipart/form-data")
                || essence.eq_ignore_ascii_case("text/plain")
        }
        "range" => value.trim_start().starts_with("bytes=") && !value.contains(','),
        _ => false,
    }
}

/// The non-safelisted header names a preflight must allow, lowercased and
/// de-duplicated. Empty means the request is a simple request.
pub fn preflight_header_names(headers: &[(String, String)]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (name, value) in headers {
        if is_safelisted_header(name, value) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if !names.iter().any(|have| have == &lower) {
            names.push(lower);
        }
    }
    names
}

/// Whether the request must be preceded by a preflight.
pub fn needs_preflight(method: &str, headers: &[(String, String)]) -> bool {
    !is_safelisted_method(method) || !preflight_header_names(headers).is_empty()
}

fn tokens(value: &str) -> impl Iterator<Item = &str> {
    value.split(',').map(str::trim).filter(|token| !token.is_empty())
}

/// One response header by case-insensitive name from a raw header list. Used by
/// subresources (images), whose responses arrive as a header list rather than a
/// fully parsed `ResponseHead`; the policy below stays the single source of
/// truth for both.
pub fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
}

/// The single value of a CORS response header, or an error when the server sent
/// a list, which is never a valid origin.
fn one_origin_value(headers: &[(String, String)]) -> Result<&str, &'static str> {
    let value = header_value(headers, "access-control-allow-origin")
        .ok_or("the response did not grant cross-origin access with Access-Control-Allow-Origin")?;
    if value.contains(',') {
        return Err("Access-Control-Allow-Origin is a list, not one origin");
    }
    Ok(value.trim())
}

/// Applies the CORS check for one response head.
pub fn allow_origin(head: &ResponseHead, origin: &Origin, credentials_required: bool) -> Result<(), &'static str> {
    allow_origin_headers(&head.headers, origin, credentials_required)
}

/// Applies the CORS origin check to a raw header list.
pub fn allow_origin_headers(headers: &[(String, String)], origin: &Origin, credentials_required: bool) -> Result<(), &'static str> {
    let value = one_origin_value(headers)?;
    if value == "*" {
        if credentials_required {
            return Err("a credentialed request cannot use a wildcard Access-Control-Allow-Origin");
        }
        return Ok(());
    }
    if origin.is_opaque() {
        return Err("an opaque document origin can only be granted access by a wildcard");
    }
    if !origin.matches_allow_origin(value) {
        return Err("Access-Control-Allow-Origin does not name this document origin");
    }
    Ok(())
}

/// Applies the credential grant required by `credentials: "include"`.
pub fn allow_credentials(head: &ResponseHead) -> Result<(), &'static str> {
    credential_grant(&head.headers)
}

fn credential_grant(headers: &[(String, String)]) -> Result<(), &'static str> {
    match header_value(headers, "access-control-allow-credentials") {
        Some(value) if value.trim().eq_ignore_ascii_case("true") => Ok(()),
        _ => Err("a credentialed request needs Access-Control-Allow-Credentials: true"),
    }
}

/// Applies the response policy for one cross-origin response.
pub fn allow_response(head: &ResponseHead, origin: &Origin, credentials_required: bool) -> Result<(), &'static str> {
    allow_response_headers(&head.headers, origin, credentials_required)
}

/// Applies the response policy to a raw header list, for responses that are not
/// a parsed `ResponseHead` (CORS-requested images).
pub fn allow_response_headers(headers: &[(String, String)], origin: &Origin, credentials_required: bool) -> Result<(), &'static str> {
    allow_origin_headers(headers, origin, credentials_required)?;
    if credentials_required {
        credential_grant(headers)?;
    }
    Ok(())
}

/// Validates a preflight response against the method and headers it must cover.
pub fn preflight_allows(
    head: &ResponseHead,
    origin: &Origin,
    credentials_required: bool,
    method: &str,
    names: &[String],
) -> Result<(), &'static str> {
    if !(200..300).contains(&head.status) {
        return Err("the preflight request was refused");
    }
    allow_response(head, origin, credentials_required)?;
    let allowed_methods = head.header("access-control-allow-methods").unwrap_or("");
    if !tokens(allowed_methods).any(|token| token == "*" || token.eq_ignore_ascii_case(method)) {
        return Err("the preflight response did not allow this method");
    }
    if !names.is_empty() {
        let allowed_headers = head.header("access-control-allow-headers").unwrap_or("");
        for name in names {
            if !tokens(allowed_headers).any(|token| token == "*" || token.eq_ignore_ascii_case(name)) {
                return Err("the preflight response did not allow a request header");
            }
        }
    }
    Ok(())
}

/// Response headers a cross-origin page may read without an explicit grant.
pub fn is_safelisted_response_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "cache-control" | "content-language" | "content-length" | "content-type" | "expires" | "last-modified" | "pragma"
    )
}

/// The names listed in `Access-Control-Expose-Headers`, lowercased.
pub fn exposed_names(head: &ResponseHead) -> Vec<String> {
    head.header("access-control-expose-headers")
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| name.to_ascii_lowercase())
        .collect()
}

/// Whether one response header may be shown to a cross-origin page.
/// `Set-Cookie` is never exposed: cookies are readable only through
/// `document.cookie` for the document's own host.
pub fn header_visible(name: &str, cross_origin: bool, exposed: &[String]) -> bool {
    if name.eq_ignore_ascii_case("set-cookie") || name.eq_ignore_ascii_case("set-cookie2") {
        return false;
    }
    if !cross_origin || is_safelisted_response_header(name) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    exposed.iter().any(|allowed| allowed == "*" || allowed == &lower)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn head(status: u16, headers: &[(&str, &str)]) -> ResponseHead {
        ResponseHead {
            status,
            headers: headers.iter().map(|(name, value)| (String::from(*name), String::from(*value))).collect(),
            version: (1, 1),
            body_start: 0,
        }
    }

    fn site() -> Origin {
        Origin::of(&super::super::url::Url::parse("http://example.com/page").expect("url"), 0)
    }

    #[test]
    fn denies_without_an_allow_header() {
        let response = head(200, &[]);
        assert!(allow_response(&response, &site(), false).is_err());
        assert!(allow_response(&head(200, &[("access-control-allow-origin", "")]), &site(), false).is_err());
        assert!(allow_response(&head(200, &[("access-control-allow-origin", "http://other.example")]), &site(), false).is_err());
        assert!(allow_response(&head(200, &[("access-control-allow-origin", "http://example.com:81")]), &site(), false).is_err());
    }

    #[test]
    fn wildcard_and_exact_origin_allow() {
        assert!(allow_response(&head(200, &[("access-control-allow-origin", "*")]), &site(), false).is_ok());
        assert!(allow_response(&head(200, &[("access-control-allow-origin", "http://example.com")]), &site(), false).is_ok());
        // A wildcard is not a credential grant.
        assert!(allow_response(&head(200, &[("access-control-allow-origin", "*")]), &site(), true).is_err());
        // Credentials need the exact origin and the boolean grant.
        assert!(allow_response(&head(200, &[("access-control-allow-origin", "http://example.com")]), &site(), true).is_err());
        assert!(
            allow_response(
                &head(200, &[("access-control-allow-origin", "http://example.com"), ("access-control-allow-credentials", "true"),]),
                &site(),
                true
            )
            .is_ok()
        );
    }

    #[test]
    fn the_raw_header_policy_used_by_cors_images_matches_the_parsed_head_policy() {
        let raw = |value: Option<&str>| -> Vec<(String, String)> {
            value.map(|value| vec![(String::from("access-control-allow-origin"), String::from(value))]).unwrap_or_default()
        };
        // A wildcard grants a no-credentials subresource but never a
        // credentialed one; an exact naming of the document origin grants.
        assert!(allow_response_headers(&raw(Some("*")), &site(), false).is_ok());
        assert!(allow_response_headers(&raw(Some("*")), &site(), true).is_err());
        assert!(allow_response_headers(&raw(Some("http://example.com")), &site(), false).is_ok());
        assert!(allow_response_headers(&raw(Some("http://other.example")), &site(), false).is_err());
        assert!(allow_response_headers(&raw(None), &site(), false).is_err());
        assert!(allow_response_headers(&raw(Some("http://example.com, http://other.example")), &site(), false).is_err());
    }

    #[test]
    fn opaque_origin_needs_a_wildcard_and_never_an_echo() {
        let local = Origin::Opaque(3);
        assert!(allow_response(&head(200, &[("access-control-allow-origin", "*")]), &local, false).is_ok());
        assert!(allow_response(&head(200, &[("access-control-allow-origin", "null")]), &local, false).is_err());
        assert!(allow_response(&head(200, &[("access-control-allow-origin", "file:///home/a.html")]), &local, false).is_err());
    }

    #[test]
    fn classifies_simple_and_preflighted_requests() {
        assert!(!needs_preflight("GET", &[]));
        assert!(!needs_preflight("POST", &[(String::from("Content-Type"), String::from("text/plain; charset=utf-8"))]));
        assert!(!needs_preflight("GET", &[(String::from("Accept-Language"), String::from("en"))]));
        assert!(needs_preflight("PUT", &[]));
        assert!(needs_preflight("DELETE", &[]));
        assert!(needs_preflight("GET", &[(String::from("X-Stoat"), String::from("1"))]));
        assert!(needs_preflight("POST", &[(String::from("Content-Type"), String::from("application/json"))]));
        assert_eq!(preflight_header_names(&[(String::from("X-Stoat"), String::from("1"))]), vec![String::from("x-stoat")]);
        assert_eq!(
            preflight_header_names(&[
                (String::from("X-A"), String::from("1")),
                (String::from("x-a"), String::from("2")),
                (String::from("Accept"), String::from("*/*")),
            ]),
            vec![String::from("x-a")]
        );
    }

    #[test]
    fn preflight_must_cover_method_and_every_header() {
        let granted = head(
            200,
            &[
                ("access-control-allow-origin", "http://example.com"),
                ("access-control-allow-methods", "POST, GET"),
                ("access-control-allow-headers", "X-Stoat"),
            ],
        );
        let names = vec![String::from("x-stoat")];
        assert!(preflight_allows(&granted, &site(), false, "POST", &names).is_ok());
        assert!(preflight_allows(&granted, &site(), false, "PUT", &names).is_err());
        assert!(preflight_allows(&granted, &site(), false, "POST", &[String::from("x-other")]).is_err());
        assert!(preflight_allows(&head(403, &[]), &site(), false, "POST", &names).is_err());
        assert!(
            preflight_allows(&head(200, &[("access-control-allow-origin", "http://example.com")]), &site(), false, "POST", &names).is_err()
        );
    }

    #[test]
    fn credential_modes_decide_cookie_reach() {
        assert!(Credentials::SameOrigin.sends_cookies(true));
        assert!(Credentials::Include.sends_cookies(true));
        assert!(!Credentials::Omit.sends_cookies(true));
        assert!(!Credentials::SameOrigin.sends_cookies(false));
        assert!(Credentials::Include.sends_cookies(false));
        assert!(!Credentials::Omit.sends_cookies(false));
        assert!(Credentials::Include.needs_allow_credentials(true));
        assert!(!Credentials::Include.needs_allow_credentials(false));
        assert!(!Credentials::SameOrigin.needs_allow_credentials(true));
        assert!(!Credentials::Omit.needs_allow_credentials(true));
        assert_eq!(Credentials::parse("include"), Credentials::Include);
        assert_eq!(Credentials::parse("bogus"), Credentials::SameOrigin);
    }

    #[test]
    fn cross_origin_headers_are_filtered() {
        let exposed = vec![String::from("x-stoat-secret")];
        assert!(header_visible("Content-Type", true, &exposed));
        assert!(header_visible("X-Stoat-Secret", true, &exposed));
        assert!(header_visible("x-stoat-secret", true, &exposed));
        assert!(!header_visible("X-Hidden-Secret", true, &exposed));
        assert!(!header_visible("Set-Cookie", false, &exposed));
        assert!(!header_visible("set-cookie", true, &exposed));
        assert!(header_visible("X-Hidden-Secret", false, &exposed));
    }
}
