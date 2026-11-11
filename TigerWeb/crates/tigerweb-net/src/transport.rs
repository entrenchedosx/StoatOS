//! Byte-stream transport abstraction and the host TCP/TLS implementation.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use crate::NetError;

/// A bidirectional byte stream. Both cleartext TCP and TLS streams implement
/// this, so the HTTP parser is transport-agnostic.
pub trait Connection: Read + Write + Send {}
impl<T: Read + Write + Send> Connection for T {}

/// Opens connections to a host. TigerOS will implement this over its own
/// socket and TLS services.
pub trait Transport: Send + Sync {
    fn open(
        &self,
        host: &str,
        port: u16,
        tls: bool,
        connect_timeout: Duration,
        read_timeout: Duration,
    ) -> Result<Box<dyn Connection>, NetError>;
}

/// Host implementation using `std::net::TcpStream` and rustls.
#[derive(Clone, Copy, Debug, Default)]
pub struct StdTransport;

impl Transport for StdTransport {
    fn open(
        &self,
        host: &str,
        port: u16,
        tls: bool,
        connect_timeout: Duration,
        read_timeout: Duration,
    ) -> Result<Box<dyn Connection>, NetError> {
        if host.is_empty() {
            return Err(NetError::MissingHost);
        }
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let addresses = (host, port).to_socket_addrs().map_err(|err| NetError::Connect(format!("cannot resolve {host}: {err}")))?;

        let mut stream: Option<TcpStream> = None;
        let mut last_error: Option<std::io::Error> = None;
        for address in addresses {
            match TcpStream::connect_timeout(&address, connect_timeout) {
                Ok(connected) => {
                    stream = Some(connected);
                    break;
                }
                Err(err) => last_error = Some(err),
            }
        }
        let stream = match stream {
            Some(stream) => stream,
            None => {
                return Err(match last_error {
                    Some(err) if err.kind() == std::io::ErrorKind::TimedOut => NetError::Timeout,
                    Some(err) => NetError::Connect(err.to_string()),
                    None => NetError::Connect("no addresses resolved".to_string()),
                })
            }
        };

        stream.set_read_timeout(Some(read_timeout)).map_err(NetError::from)?;
        stream.set_write_timeout(Some(read_timeout)).map_err(NetError::from)?;
        let _ = stream.set_nodelay(true);

        if !tls {
            return Ok(Box::new(stream));
        }

        #[cfg(feature = "tls")]
        {
            let config = tls_config()?;
            let server_name = rustls::pki_types::ServerName::try_from(host.to_string())
                .map_err(|_| NetError::Tls(format!("invalid TLS server name '{host}'")))?;
            let connection = rustls::ClientConnection::new(config, server_name).map_err(|err| NetError::Tls(err.to_string()))?;
            Ok(Box::new(rustls::StreamOwned::new(connection, stream)))
        }
        #[cfg(not(feature = "tls"))]
        {
            let _ = stream;
            Err(NetError::TlsUnavailable)
        }
    }
}

#[cfg(feature = "tls")]
fn tls_config() -> Result<Arc<rustls::ClientConfig>, NetError> {
    use std::sync::OnceLock;

    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    let config = CONFIG.get_or_init(build_tls_config);
    config.as_ref().map(Arc::clone).map_err(|err| NetError::Tls(err.clone()))
}

#[cfg(feature = "tls")]
fn build_tls_config() -> Result<Arc<rustls::ClientConfig>, String> {
    // Install the ring provider once. A second installation (e.g. from another
    // component) is harmless.
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if roots.is_empty() {
        return Err("no trust anchors available".to_string());
    }

    let mut config = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
    // We only implement HTTP/1.1; do not let a server negotiate h2.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_hosts() {
        let result = StdTransport.open("", 80, false, Duration::from_millis(10), Duration::from_millis(10));
        assert!(matches!(result, Err(NetError::MissingHost)));
    }

    #[test]
    fn connection_refused_is_typed() {
        // Port 1 on loopback is almost certainly closed.
        let result = StdTransport.open("127.0.0.1", 1, false, Duration::from_millis(150), Duration::from_millis(150));
        assert!(matches!(result, Err(NetError::Connect(_)) | Err(NetError::Timeout)));
    }
}
