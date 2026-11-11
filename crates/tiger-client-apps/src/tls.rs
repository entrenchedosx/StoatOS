//! A non-blocking TLS 1.2/1.3 client over any byte stream, built on rustls'
//! unbuffered API (which needs no operating-system threads or sockets) with the
//! pure-Rust RustCrypto provider. Certificates are verified against the
//! Mozilla root list plus any roots the system adds; verification is never
//! disabled and there is no way to continue past a certificate error.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use rustls::client::UnbufferedClientConnection;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::time_provider::TimeProvider;
use rustls::unbuffered::{ConnectionState, EncodeError, EncryptError, InsufficientSizeError, UnbufferedStatus};
use rustls::{CertificateError, ClientConfig, Error, RootCertStore};

/// What one read of the underlying transport produced.
pub enum IoRead {
    Data(usize),
    Pending,
    Closed,
}

/// The encrypted byte stream under TLS (a TCP connection).
pub trait Io {
    fn read(&mut self, buffer: &mut [u8]) -> Result<IoRead, String>;
    fn write_all(&mut self, data: &[u8]) -> Result<(), String>;
}

/// Wall-clock time for certificate validity checks (seconds since the Unix epoch).
pub struct Clock(pub fn() -> Option<u64>);

impl core::fmt::Debug for Clock {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Clock")
    }
}

impl TimeProvider for Clock {
    fn current_time(&self) -> Option<UnixTime> {
        (self.0)().map(|seconds| UnixTime::since_unix_epoch(core::time::Duration::from_secs(seconds)))
    }
}

/// Builds the shared client configuration: protocol versions, the RustCrypto
/// provider, the Mozilla roots and `extra_roots` (DER certificates installed
/// on this system).
pub fn client_config(clock: fn() -> Option<u64>, extra_roots: &[Vec<u8>]) -> Result<Arc<ClientConfig>, String> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for der in extra_roots {
        // An unusable file must not silently weaken or break the store.
        roots.add(CertificateDer::from(der.clone())).map_err(|e| format!("invalid installed root certificate: {e}"))?;
    }
    let provider = Arc::new(rustls_rustcrypto::provider());
    let config = ClientConfig::builder_with_details(provider, Arc::new(Clock(clock)))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS setup failed: {e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// A readable description of a TLS failure, with certificate problems named.
pub fn describe(error: &Error) -> String {
    match error {
        Error::InvalidCertificate(problem) => match problem {
            CertificateError::UnknownIssuer => String::from("the site's certificate was issued by an authority this system does not trust"),
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => {
                String::from("the site's certificate has expired (or this computer's clock is wrong)")
            }
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
                String::from("the site's certificate is not valid yet (or this computer's clock is wrong)")
            }
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
                String::from("the site's certificate is not valid for this address")
            }
            CertificateError::BadSignature => String::from("the site's certificate has an invalid signature"),
            CertificateError::Revoked => String::from("the site's certificate has been revoked"),
            other => format!("the site's certificate was rejected: {other:?}"),
        },
        Error::FailedToGetCurrentTime => String::from("this computer has no trustworthy clock, so certificates cannot be checked"),
        Error::AlertReceived(alert) => format!("the server refused the secure connection: {alert:?}"),
        Error::NoCertificatesPresented => String::from("the server presented no certificate"),
        other => format!("secure connection failed: {other}"),
    }
}

/// One TLS session.
pub struct Tls {
    conn: UnbufferedClientConnection,
    incoming: Vec<u8>,
    outgoing: Vec<u8>,
    plain: Vec<u8>,
    to_send: Vec<u8>,
    done: bool,
    closed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Goal {
    Handshake,
    Write,
    Read,
}

enum Next {
    Continue,
    NeedInput,
    Idle,
    Stop,
}

impl Tls {
    pub fn new(config: Arc<ClientConfig>, host: &str) -> Result<Tls, String> {
        let name = ServerName::try_from(host.to_string()).map_err(|_| format!("{host} is not a valid server name"))?;
        let conn = UnbufferedClientConnection::new(config, name).map_err(|e| describe(&e))?;
        Ok(Tls { conn, incoming: Vec::new(), outgoing: Vec::new(), plain: Vec::new(), to_send: Vec::new(), done: false, closed: false })
    }

    /// Advances the handshake. `Ok(true)` once application data can flow.
    pub fn handshake(&mut self, io: &mut dyn Io) -> Result<bool, String> {
        if self.done {
            return Ok(true);
        }
        self.drive(io, Goal::Handshake)?;
        Ok(self.done)
    }

    /// Encrypts and sends `data`.
    pub fn write(&mut self, io: &mut dyn Io, data: &[u8]) -> Result<(), String> {
        self.to_send.extend_from_slice(data);
        self.drive(io, Goal::Write)?;
        if !self.to_send.is_empty() {
            return Err(String::from("the secure connection is not ready to send"));
        }
        Ok(())
    }

    /// Reads decrypted bytes.
    pub fn read(&mut self, io: &mut dyn Io, out: &mut [u8]) -> Result<IoRead, String> {
        if self.plain.is_empty() && !self.closed {
            self.drive(io, Goal::Read)?;
        }
        if !self.plain.is_empty() {
            let n = out.len().min(self.plain.len());
            out[..n].copy_from_slice(&self.plain[..n]);
            self.plain.drain(..n);
            return Ok(IoRead::Data(n));
        }
        Ok(if self.closed { IoRead::Closed } else { IoRead::Pending })
    }

    fn drive(&mut self, io: &mut dyn Io, goal: Goal) -> Result<(), String> {
        let mut buffer = [0u8; 4096];
        // Bounded so a misbehaving peer cannot hold the browser in this loop.
        for _ in 0..10_000 {
            let Tls { conn, incoming, outgoing, plain, to_send, done, closed } = self;
            let UnbufferedStatus { mut discard, state } = conn.process_tls_records(incoming);
            let next = match state.map_err(|e| describe(&e))? {
                ConnectionState::ReadTraffic(mut traffic) => {
                    while let Some(record) = traffic.next_record() {
                        let record = record.map_err(|e| describe(&e))?;
                        plain.extend_from_slice(record.payload);
                        discard += record.discard;
                    }
                    if goal == Goal::Read { Next::Stop } else { Next::Continue }
                }
                ConnectionState::EncodeTlsData(mut encode) => {
                    let start = outgoing.len();
                    let mut size = 1024;
                    loop {
                        outgoing.resize(start + size, 0);
                        match encode.encode(&mut outgoing[start..]) {
                            Ok(written) => {
                                outgoing.truncate(start + written);
                                break;
                            }
                            Err(EncodeError::InsufficientSize(InsufficientSizeError { required_size })) => size = required_size,
                            Err(EncodeError::AlreadyEncoded) => {
                                outgoing.truncate(start);
                                break;
                            }
                        }
                    }
                    Next::Continue
                }
                ConnectionState::TransmitTlsData(transmit) => {
                    io.write_all(outgoing)?;
                    outgoing.clear();
                    transmit.done();
                    Next::Continue
                }
                ConnectionState::BlockedHandshake => Next::NeedInput,
                ConnectionState::WriteTraffic(mut traffic) => {
                    *done = true;
                    if to_send.is_empty() {
                        Next::Idle
                    } else {
                        let start = outgoing.len();
                        let mut size = to_send.len() + 64;
                        loop {
                            outgoing.resize(start + size, 0);
                            match traffic.encrypt(to_send, &mut outgoing[start..]) {
                                Ok(written) => {
                                    outgoing.truncate(start + written);
                                    break;
                                }
                                Err(EncryptError::InsufficientSize(InsufficientSizeError { required_size })) => size = required_size,
                                Err(EncryptError::EncryptExhausted) => {
                                    return Err(String::from("the secure connection needs to be renewed"));
                                }
                            }
                        }
                        to_send.clear();
                        io.write_all(outgoing)?;
                        outgoing.clear();
                        Next::Continue
                    }
                }
                ConnectionState::PeerClosed | ConnectionState::Closed => {
                    *closed = true;
                    Next::Stop
                }
                _ => return Err(String::from("unexpected TLS state")),
            };
            incoming.drain(..discard);
            match next {
                Next::Continue => {}
                Next::Stop => return Ok(()),
                Next::Idle => {
                    if goal != Goal::Read || !read_more(io, incoming, closed, &mut buffer)? {
                        return Ok(());
                    }
                }
                Next::NeedInput => {
                    if !read_more(io, incoming, closed, &mut buffer)? {
                        if *closed && !*done {
                            return Err(String::from("the server closed the connection during the secure handshake"));
                        }
                        return Ok(());
                    }
                }
            }
        }
        Err(String::from("the secure connection made no progress"))
    }
}

/// Pulls available bytes from the transport. False when none are ready (or it closed).
fn read_more(io: &mut dyn Io, incoming: &mut Vec<u8>, closed: &mut bool, buffer: &mut [u8]) -> Result<bool, String> {
    match io.read(buffer)? {
        IoRead::Data(n) => {
            incoming.extend_from_slice(&buffer[..n]);
            Ok(true)
        }
        IoRead::Pending => Ok(false),
        IoRead::Closed => {
            *closed = true;
            Ok(false)
        }
    }
}
