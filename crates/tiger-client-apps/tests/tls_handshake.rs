use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tiger_client_apps::tls::{Io, IoRead, Tls, client_config};

const CERTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/tls");

struct Net(TcpStream);

impl Io for Net {
    fn read(&mut self, buffer: &mut [u8]) -> Result<IoRead, String> {
        match self.0.read(buffer) {
            Ok(0) => Ok(IoRead::Closed),
            Ok(n) => Ok(IoRead::Data(n)),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(IoRead::Pending),
            Err(e) => Err(e.to_string()),
        }
    }
    fn write_all(&mut self, data: &[u8]) -> Result<(), String> {
        let mut sent = 0;
        while sent < data.len() {
            match self.0.write(&data[sent..]) {
                Ok(n) => sent += n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(1)),
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }
}

fn now() -> Option<u64> {
    Some(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs())
}

fn serve(chain: &str, key: &str) -> u16 {
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_file_iter(format!("{CERTS}/{chain}")).unwrap().map(|c| c.unwrap()).collect();
    let key = PrivateKeyDer::from_pem_file(format!("{CERTS}/{key}")).unwrap();
    let provider = Arc::new(rustls_rustcrypto::provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let config = config.clone();
            std::thread::spawn(move || {
                let mut conn = rustls::ServerConnection::new(config).unwrap();
                let mut tls = rustls::Stream::new(&mut conn, &mut stream);
                let mut request = [0u8; 1024];
                if tls.read(&mut request).is_err() {
                    return;
                }
                let body = "hello over tls";
                let _ = tls
                    .write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
                let _ = tls.flush();
                conn.send_close_notify();
                let _ = conn.write_tls(&mut stream);
            });
        }
    });
    port
}

fn fetch(port: u16, host: &str, roots: &[Vec<u8>]) -> Result<String, String> {
    let config = client_config(now, roots)?;
    let stream = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    stream.set_nonblocking(true).unwrap();
    let mut io = Net(stream);
    let mut tls = Tls::new(config, host)?;
    let start = std::time::Instant::now();
    while !tls.handshake(&mut io)? {
        assert!(start.elapsed() < Duration::from_secs(60), "handshake timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
    tls.write(&mut io, b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")?;
    let mut out = Vec::new();
    let mut buffer = [0u8; 512];
    loop {
        assert!(start.elapsed() < Duration::from_secs(60), "read timed out");
        match tls.read(&mut io, &mut buffer)? {
            IoRead::Data(n) => out.extend_from_slice(&buffer[..n]),
            IoRead::Pending => std::thread::sleep(Duration::from_millis(2)),
            IoRead::Closed => break,
        }
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn ca() -> Vec<u8> {
    std::fs::read(format!("{CERTS}/ca.der")).unwrap()
}

#[test]
fn trusted_certificate_works_for_a_name_and_an_address() {
    let port = serve("good.pem", "good.key");
    let page = fetch(port, "tiger.test", &[ca()]).expect("trusted chain");
    assert!(page.ends_with("hello over tls"), "{page}");
    let page = fetch(port, "127.0.0.1", &[ca()]).expect("IP SAN");
    assert!(page.ends_with("hello over tls"), "{page}");
}

#[test]
fn unknown_issuer_is_rejected() {
    let port = serve("good.pem", "good.key");
    let error = fetch(port, "tiger.test", &[]).expect_err("must not trust an unknown CA");
    assert!(error.contains("does not trust"), "{error}");
}

#[test]
fn expired_certificate_is_rejected() {
    let port = serve("expired.pem", "expired.key");
    let error = fetch(port, "127.0.0.1", &[ca()]).expect_err("expired");
    assert!(error.contains("has expired"), "{error}");
}

#[test]
fn certificate_from_an_untrusted_issuer_is_rejected_even_when_the_name_matches() {
    let port = serve("untrusted.pem", "untrusted.key");
    let error = fetch(port, "127.0.0.1", &[ca()]).expect_err("rogue CA");
    assert!(error.contains("does not trust"), "{error}");
}

#[test]
fn a_clock_that_is_unset_means_no_trust() {
    let port = serve("good.pem", "good.key");
    let config = tiger_client_apps::tls::client_config(|| None, &[ca()]).unwrap();
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.set_nonblocking(true).unwrap();
    let mut io = Net(stream);
    let mut tls = Tls::new(config, "127.0.0.1").unwrap();
    let mut result = Ok(false);
    for _ in 0..2000 {
        result = tls.handshake(&mut io);
        if !matches!(result, Ok(false)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let error = result.expect_err("no clock, no verification");
    assert!(error.contains("clock"), "{error}");
}

#[test]
fn wrong_name_is_rejected() {
    let port = serve("good.pem", "good.key");
    let error = fetch(port, "other.test", &[ca()]).expect_err("name mismatch");
    assert!(error.contains("not valid for this address"), "{error}");
}
