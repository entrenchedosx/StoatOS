//! TCP and TLS connections for the browser, over the StoatOS system calls.
//!
//! Resolution blocks for the kernel's resolver timeout; connecting, the TLS
//! handshake and receiving are non-blocking, so the browser keeps repainting
//! while a page arrives. `https` connections are verified against the Mozilla
//! root list plus any DER certificates installed under `/etc/ssl/certs`; a
//! certificate that does not verify ends the connection with an explanation and
//! there is no way to proceed anyway.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::tls::{self, Io, IoRead, Tls};

const SOCKET: usize = 73;
const CONNECT: usize = 75;
const SEND: usize = 78;
const RECV: usize = 79;
const RESOLVE: usize = 87;
const CLOSE: usize = 59;
const FCNTL: usize = 72;
const POLL: usize = 86;
const CLOCK_GETTIME: usize = 71;
const GETRANDOM: usize = 110;
const F_SETFL: usize = 4;
const O_NONBLOCK: usize = 0o4000;
const EINPROGRESS: i64 = -115;
const POLLOUT: i16 = 4;
const POLLERR_HUP_NVAL: i16 = 8 | 16 | 32;
const AF_INET: usize = 2;
const SOCK_STREAM: usize = 1;
const MSG_DONTWAIT: usize = 0x40;
const MSG_NOSIGNAL: usize = 0x4000;
const ROOT_DIR: &str = "/etc/ssl/certs";
/// A clock earlier than this has not been set: certificate dates cannot be judged.
const EARLIEST_PLAUSIBLE_UNIX: u64 = 1_735_689_600; // 2025-01-01

fn sys(number: usize, a: usize, b: usize, c: usize, d: usize) -> i64 {
    // SAFETY: every caller passes pointers to live local buffers with matching lengths.
    unsafe { stoat_rt::syscall(number, a, b, c, d) }
}

fn describe(code: i64) -> String {
    let text = match -code {
        2 => "not found",
        11 => "try again",
        13 => "permission denied",
        98 => "address in use",
        101 => "network is unreachable",
        104 => "connection reset by the server",
        110 => "the connection timed out",
        111 => "connection refused",
        113 => "no route to host",
        _ => "",
    };
    if text.is_empty() { format!("network error {}", -code) } else { String::from(text) }
}

fn parse_ipv4(text: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = text.split('.');
    for slot in &mut out {
        *slot = parts.next()?.parse().ok()?;
    }
    if parts.next().is_some() { None } else { Some(out) }
}

/// Seconds since the Unix epoch from the system clock, or `None` if it is unset.
fn unix_now() -> Option<u64> {
    let mut out = [0u8; 16];
    if sys(CLOCK_GETTIME, 0, out.as_mut_ptr() as usize, 0, 0) < 0 {
        return None;
    }
    let seconds = i64::from_le_bytes(out[..8].try_into().ok()?);
    u64::try_from(seconds).ok().filter(|&s| s >= EARLIEST_PLAUSIBLE_UNIX)
}

/// Random bytes for the TLS library, from the kernel's generator (`GETRANDOM`).
fn stoat_random(buffer: &mut [u8]) -> Result<(), getrandom::Error> {
    for chunk in buffer.chunks_mut(256) {
        let n = sys(GETRANDOM, chunk.as_mut_ptr() as usize, chunk.len(), 0, 0);
        if n != chunk.len() as i64 {
            return Err(getrandom::Error::UNSUPPORTED);
        }
    }
    Ok(())
}
getrandom::register_custom_getrandom!(stoat_random);

/// Fills `bytes` from the kernel's generator. Returns false when the system
/// call is unavailable, so a caller can fall back instead of failing.
pub fn random(bytes: &mut [u8]) -> bool {
    for chunk in bytes.chunks_mut(256) {
        let n = sys(GETRANDOM, chunk.as_mut_ptr() as usize, chunk.len(), 0, 0);
        if n != chunk.len() as i64 {
            return false;
        }
    }
    true
}

/// The TLS settings shared by every secure connection: built once, on first use.
pub struct TlsContext {
    config: Arc<rustls::ClientConfig>,
    roots_installed: usize,
}

impl TlsContext {
    pub fn roots_installed(&self) -> usize {
        self.roots_installed
    }

    pub fn load() -> Result<TlsContext, String> {
        let mut extra: Vec<Vec<u8>> = Vec::new();
        let listing = crate::fs::with(|fs| fs.read_dir(ROOT_DIR));
        if let Ok(entries) = listing {
            for entry in entries {
                if entry.name.ends_with(".der") || entry.name.ends_with(".crt") {
                    let path = format!("{ROOT_DIR}/{}", entry.name);
                    if let Ok(bytes) = crate::fs::with(|fs| fs.read_file(&path)) {
                        extra.push(bytes);
                    }
                }
            }
        }
        let installed = extra.len();
        Ok(TlsContext { config: tls::client_config(unix_now, &extra)?, roots_installed: installed })
    }
}

struct Tcp {
    fd: usize,
}

impl Io for Tcp {
    fn read(&mut self, buffer: &mut [u8]) -> Result<IoRead, String> {
        let n = sys(RECV, self.fd, buffer.as_mut_ptr() as usize, buffer.len(), MSG_DONTWAIT);
        match n {
            0 => Ok(IoRead::Closed),
            n if n > 0 => Ok(IoRead::Data(n as usize)),
            -11 => Ok(IoRead::Pending),
            // A reset after the server has said everything it wanted to is
            // reported as the end of the stream; the response parser decides
            // whether what arrived is complete.
            -104 => Ok(IoRead::Closed),
            other => Err(format!("receiving failed: {}", describe(other))),
        }
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut sent = 0;
        let mut stalls = 0;
        while sent < bytes.len() {
            let n = sys(SEND, self.fd, bytes[sent..].as_ptr() as usize, bytes.len() - sent, MSG_NOSIGNAL);
            if n == -11 {
                // The send buffer is full: give the network stack a moment.
                stalls += 1;
                if stalls > 2000 {
                    return Err(String::from("sending timed out"));
                }
                let _ = stoat_rt::sleep(2);
                continue;
            }
            if n < 0 {
                return Err(format!("sending failed: {}", describe(n)));
            }
            if n == 0 {
                return Err(String::from("the server closed the connection"));
            }
            sent += n as usize;
        }
        Ok(())
    }
}

pub struct Connection {
    tcp: Tcp,
    connected: bool,
    tls: Option<Tls>,
}

/// Resolves `host` to an IPv4 address through the kernel resolver, or parses
/// a literal address. The caller can cache the result: the system call blocks
/// for as long as the resolver's own retry schedule allows.
pub fn resolve(host: &str) -> Result<[u8; 4], String> {
    if let Some(address) = parse_ipv4(host) {
        return Ok(address);
    }
    let mut out = [0u8; 4];
    let result = sys(RESOLVE, host.as_ptr() as usize, host.len(), out.as_mut_ptr() as usize, 0);
    if result < 0 {
        Err(if result == -2 || result == -22 {
            format!("the address {host} could not be found")
        } else {
            format!("name lookup for {host} failed: {}", describe(result))
        })
    } else {
        Ok(out)
    }
}

impl Connection {
    /// Resolves `host` and starts a non-blocking connection. `secure` selects TLS,
    /// which needs `context`.
    pub fn begin(host: &str, port: u16, secure: Option<&TlsContext>) -> Result<Connection, String> {
        let address = resolve(host)?;
        Connection::begin_resolved(host, port, secure, address)
    }

    /// Starts a non-blocking connection to an address that is already known.
    /// `host` is still the TLS server name, so verification is unchanged.
    pub fn begin_resolved(host: &str, port: u16, secure: Option<&TlsContext>, address: [u8; 4]) -> Result<Connection, String> {
        let tls = match secure {
            Some(context) => Some(Tls::new(context.config.clone(), host)?),
            None => None,
        };
        let fd = sys(SOCKET, AF_INET, SOCK_STREAM, 0, 0);
        if fd < 0 {
            return Err(format!("cannot create a socket: {}", describe(fd)));
        }
        let mut sockaddr = [0u8; 16];
        sockaddr[0] = AF_INET as u8;
        sockaddr[2..4].copy_from_slice(&port.to_be_bytes());
        sockaddr[4..8].copy_from_slice(&address);
        let mut connection = Connection { tcp: Tcp { fd: fd as usize }, connected: false, tls };
        sys(FCNTL, connection.tcp.fd, F_SETFL, O_NONBLOCK, 0);
        let result = sys(CONNECT, connection.tcp.fd, sockaddr.as_ptr() as usize, sockaddr.len(), 0);
        if result == 0 {
            connection.connected = true;
        } else if result != EINPROGRESS {
            return Err(format!("cannot connect to {host}:{port}: {}", describe(result)));
        }
        Ok(connection)
    }

    /// Whether the connection (including the TLS handshake) is ready for the
    /// request. `Err` means it failed, with the reason.
    pub fn connected(&mut self) -> Result<bool, String> {
        if !self.connected {
            let mut record = [0u8; 8];
            record[..4].copy_from_slice(&(self.tcp.fd as i32).to_le_bytes());
            record[4..6].copy_from_slice(&POLLOUT.to_le_bytes());
            let ready = sys(POLL, record.as_mut_ptr() as usize, 1, 0, 0);
            if ready < 0 {
                return Err(format!("polling the connection failed: {}", describe(ready)));
            }
            let revents = i16::from_le_bytes([record[6], record[7]]);
            if revents & POLLERR_HUP_NVAL != 0 {
                return Err(String::from("connection refused or reset by the server"));
            }
            self.connected = revents & POLLOUT != 0;
            if !self.connected {
                return Ok(false);
            }
        }
        match self.tls.as_mut() {
            Some(tls) => tls.handshake(&mut self.tcp),
            None => Ok(true),
        }
    }

    pub fn send_all(&mut self, bytes: &[u8]) -> Result<(), String> {
        match self.tls.as_mut() {
            Some(tls) => tls.write(&mut self.tcp, bytes),
            None => self.tcp.write_all(bytes),
        }
    }

    /// Reads what is available: `Some(0)` is end of stream, `None` would block.
    pub fn recv(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, String> {
        let result = match self.tls.as_mut() {
            Some(tls) => tls.read(&mut self.tcp, buffer)?,
            None => self.tcp.read(buffer)?,
        };
        Ok(match result {
            IoRead::Data(n) => Some(n),
            IoRead::Pending => None,
            IoRead::Closed => Some(0),
        })
    }

    /// Whether this connection is encrypted.
    pub fn secure(&self) -> bool {
        self.tls.is_some()
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        sys(CLOSE, self.tcp.fd, 0, 0, 0);
    }
}
