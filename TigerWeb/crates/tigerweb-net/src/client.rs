//! HTTP client: request construction, redirect policy and transport use.

use std::io::{BufReader, Write};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Duration;

use tigerweb_security::Policy;
use tigerweb_url::Url;

use crate::http::{read_response, Response};
#[cfg(test)]
use crate::transport::Connection;
use crate::transport::{StdTransport, Transport};
use crate::NetError;

/// A blocking HTTP/1.1 client. Cheap to share behind an `Arc`.
pub struct HttpClient {
    policy: Policy,
    transport: Arc<dyn Transport>,
    user_agent: String,
}

impl HttpClient {
    /// Create a client with the host TCP/TLS transport.
    pub fn new(policy: Policy) -> Self {
        HttpClient::with_transport(policy, Arc::new(StdTransport))
    }

    pub fn with_transport(policy: Policy, transport: Arc<dyn Transport>) -> Self {
        HttpClient { policy, transport, user_agent: format!("TigerWeb/{}", env!("CARGO_PKG_VERSION")) }
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    pub fn user_agent(&self) -> &str {
        &self.user_agent
    }

    /// Fetch an absolute URL, following a bounded number of redirects.
    pub fn get(&self, url: &Url) -> Result<Response, NetError> {
        let mut current = url.without_fragment();
        for hop in 0..=self.policy.limits.max_redirects {
            self.policy.check_url(&current)?;
            let raw = self.request_once(&current)?;
            if raw.is_redirect() {
                if let Some(location) = raw.header("location") {
                    if hop >= self.policy.limits.max_redirects {
                        return Err(NetError::TooManyRedirects(self.policy.limits.max_redirects));
                    }
                    let next = current.resolve(location)?;
                    self.policy.check_url(&next)?;
                    current = next.without_fragment();
                    continue;
                }
            }
            return Ok(Response {
                url: Some(current),
                status: raw.status,
                reason: raw.reason,
                headers: raw.headers,
                body: raw.body,
                content_type: raw.content_type,
            });
        }
        Err(NetError::TooManyRedirects(self.policy.limits.max_redirects))
    }

    /// Parse and fetch a string URL.
    pub fn fetch(&self, input: &str) -> Result<Response, NetError> {
        let url = Url::parse(input)?;
        self.get(&url)
    }

    fn request_once(&self, url: &Url) -> Result<Response, NetError> {
        if !url.is_network_url() {
            return Err(NetError::UnsupportedScheme(url.scheme().to_string()));
        }
        let host = url.host().ok_or(NetError::MissingHost)?;
        let port = url.port_or_default().ok_or(NetError::MissingHost)?;
        let use_tls = url.scheme() == "https";
        let limits = &self.policy.limits;

        let mut connection = self.transport.open(
            host,
            port,
            use_tls,
            Duration::from_millis(limits.connect_timeout_ms),
            Duration::from_millis(limits.read_timeout_ms),
        )?;

        let request = build_request(url, self.user_agent.as_str());
        connection.write_all(request.as_bytes()).map_err(NetError::from)?;
        connection.flush().map_err(NetError::from)?;

        let mut reader = BufReader::new(connection);
        let parsed = read_response(&mut reader, limits)?;
        Ok(Response {
            url: Some(url.clone()),
            status: parsed.status,
            reason: parsed.reason,
            headers: parsed.headers,
            body: parsed.body,
            content_type: parsed.content_type,
        })
    }
}

fn build_request(url: &Url, user_agent: &str) -> String {
    let mut target = url.path().to_string();
    if target.is_empty() {
        target.push('/');
    }
    if let Some(query) = url.query() {
        target.push('?');
        target.push_str(query);
    }

    let host = url.host().unwrap_or("");
    let host_header = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    };

    format!(
        "GET {target} HTTP/1.1\r\n\
         Host: {host_header}\r\n\
         User-Agent: {user_agent}\r\n\
         Accept: text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.1\r\n\
         Accept-Encoding: identity\r\n\
         Connection: close\r\n\
         \r\n"
    )
}

/// Fetch on a dedicated thread and deliver the result through a channel.
///
/// This is a host-adapter convenience for the desktop application. TigerOS
/// should provide an equivalent using its task scheduler rather than threads.
pub fn fetch_async(client: Arc<HttpClient>, url: Url) -> Receiver<Result<Response, NetError>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("tigerweb-fetch".to_string())
        .spawn(move || {
            let _ = sender.send(client.get(&url));
        })
        .ok();
    receiver
}

/// Test transport that returns queued canned responses and records calls.
#[cfg(test)]
struct MockTransport {
    responses: std::sync::Mutex<std::collections::VecDeque<Vec<u8>>>,
    calls: std::sync::Mutex<Vec<(String, u16, bool)>>,
}

#[cfg(test)]
impl MockTransport {
    fn new(responses: Vec<Vec<u8>>) -> Self {
        MockTransport { responses: std::sync::Mutex::new(responses.into()), calls: std::sync::Mutex::new(Vec::new()) }
    }

    fn calls(&self) -> Vec<(String, u16, bool)> {
        self.calls.lock().unwrap().clone()
    }
}

#[cfg(test)]
struct MockConnection {
    input: std::io::Cursor<Vec<u8>>,
    written: Vec<u8>,
}

#[cfg(test)]
impl std::io::Read for MockConnection {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.input.read(buf)
    }
}

#[cfg(test)]
impl std::io::Write for MockConnection {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.written.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
impl Transport for MockTransport {
    fn open(
        &self,
        host: &str,
        port: u16,
        tls: bool,
        _connect_timeout: Duration,
        _read_timeout: Duration,
    ) -> Result<Box<dyn Connection>, NetError> {
        self.calls.lock().unwrap().push((host.to_string(), port, tls));
        let response = self.responses.lock().unwrap().pop_front().ok_or_else(|| NetError::Connect("no canned response".into()))?;
        Ok(Box::new(MockConnection { input: std::io::Cursor::new(response), written: Vec::new() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tigerweb_core::ResourceLimits;

    fn client_with(responses: Vec<&[u8]>, limits: ResourceLimits) -> (HttpClient, Arc<MockTransport>) {
        let mut policy = Policy::host_development();
        policy.limits = limits;
        let transport = Arc::new(MockTransport::new(responses.into_iter().map(|bytes| bytes.to_vec()).collect()));
        let client = HttpClient::with_transport(policy, transport.clone());
        (client, transport)
    }

    fn response(body: &str) -> Vec<u8> {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html\r\n\r\n{}", body.len(), body).into_bytes()
    }

    #[test]
    fn fetches_simple_page() {
        let (client, transport) = client_with(vec![&response("<h1>Hello</h1>")], ResourceLimits::default());
        let response = client.fetch("https://example.com/a?b=1").unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"<h1>Hello</h1>");
        assert!(response.is_html());
        assert_eq!(response.url.as_ref().unwrap().to_string(), "https://example.com/a?b=1");
        assert_eq!(transport.calls(), vec![("example.com".into(), 443, true)]);
    }

    #[test]
    fn follows_relative_and_absolute_redirects() {
        let redirect_one = b"HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\n\r\n";
        let redirect_two = b"HTTP/1.1 301 Moved\r\nLocation: https://other.example/final\r\nContent-Length: 0\r\n\r\n";
        let (client, transport) = client_with(vec![redirect_one, redirect_two, &response("done")], ResourceLimits::default());
        let response = client.fetch("http://example.com/start").unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"done");
        assert_eq!(response.url.unwrap().to_string(), "https://other.example/final");
        assert_eq!(transport.calls().len(), 3);
        assert!(!transport.calls()[0].2);
        assert!(transport.calls()[2].2);
    }

    #[test]
    fn redirect_loop_is_bounded() {
        let limits = ResourceLimits { max_redirects: 2, ..ResourceLimits::default() };
        let redirect = b"HTTP/1.1 302 Found\r\nLocation: /again\r\nContent-Length: 0\r\n\r\n";
        let (client, _) = client_with(vec![redirect, redirect, redirect, redirect], limits);
        let result = client.fetch("http://example.com/");
        assert!(matches!(result, Err(NetError::TooManyRedirects(2))));
    }

    #[test]
    fn redirects_to_unsupported_schemes_are_blocked() {
        let redirect = b"HTTP/1.1 302 Found\r\nLocation: file:///C:/secret\r\nContent-Length: 0\r\n\r\n";
        let (client, _) = client_with(vec![redirect], ResourceLimits::default());
        let result = client.fetch("http://example.com/");
        assert!(matches!(result, Err(NetError::Security(_)) | Err(NetError::Url(_)) | Err(NetError::UnsupportedScheme(_))));
    }

    #[test]
    fn security_policy_blocks_before_transport() {
        let transport = Arc::new(MockTransport::new(Vec::new()));
        let client = HttpClient::with_transport(Policy::strict(), transport.clone());
        let result = client.fetch("http://127.0.0.1:8080/");
        assert!(matches!(result, Err(NetError::Security(_))));
        assert!(transport.calls().is_empty());
    }

    #[test]
    fn rejects_file_urls() {
        let (client, _) = client_with(Vec::new(), ResourceLimits::default());
        let result = client.fetch("file:///C:/x.html");
        assert!(matches!(result, Err(NetError::UnsupportedScheme(_))));
    }

    #[test]
    fn propagates_network_errors() {
        let transport = Arc::new(MockTransport::new(Vec::new()));
        let policy = Policy::host_development();
        let client = HttpClient::with_transport(policy, transport);
        let result = client.fetch("http://example.com/");
        assert!(matches!(result, Err(NetError::Connect(_))));
    }

    #[test]
    fn request_target_preserves_query_and_fragment_is_stripped() {
        let (client, _) = client_with(vec![&response("ok")], ResourceLimits::default());
        let response = client.fetch("https://example.com/path?a=1&b=2#section").unwrap();
        assert_eq!(response.url.unwrap().to_string(), "https://example.com/path?a=1&b=2");
    }
}
