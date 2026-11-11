//! TCP connections for the browser, over the TigerOS socket system calls.
//!
//! Resolution and connection block (the kernel bounds both with timeouts);
//! receiving is non-blocking so the browser keeps repainting while a page
//! arrives.

use alloc::format;
use alloc::string::String;

pub enum Recv {
    Data(usize),
    Pending,
    Closed,
}

const SOCKET: usize = 73;
const CONNECT: usize = 75;
const SEND: usize = 78;
const RECV: usize = 79;
const RESOLVE: usize = 87;
const CLOSE: usize = 59;
const FCNTL: usize = 72;
const POLL: usize = 86;
const F_SETFL: usize = 4;
const O_NONBLOCK: usize = 0o4000;
const EINPROGRESS: i64 = -115;
const POLLOUT: i16 = 4;
const POLLERR_HUP_NVAL: i16 = 8 | 16 | 32;
const AF_INET: usize = 2;
const SOCK_STREAM: usize = 1;
const MSG_DONTWAIT: usize = 0x40;
const MSG_NOSIGNAL: usize = 0x4000;

fn sys(number: usize, a: usize, b: usize, c: usize, d: usize) -> i64 {
    // SAFETY: every caller passes pointers to live local buffers with matching lengths.
    unsafe { tiger_rt::syscall(number, a, b, c, d) }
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

pub struct Connection {
    fd: usize,
    connected: bool,
}

impl Connection {
    /// Resolves `host` and starts a non-blocking connection. Name resolution
    /// can still block for the kernel's resolver timeout; the TCP handshake does
    /// not, so the window keeps painting while a slow or dead server is tried.
    pub fn begin(host: &str, port: u16) -> Result<Connection, String> {
        let address = match parse_ipv4(host) {
            Some(address) => address,
            None => {
                let mut out = [0u8; 4];
                let result = sys(RESOLVE, host.as_ptr() as usize, host.len(), out.as_mut_ptr() as usize, 0);
                if result < 0 {
                    return Err(if result == -2 || result == -22 {
                        format!("the address {host} could not be found")
                    } else {
                        format!("name lookup for {host} failed: {}", describe(result))
                    });
                }
                out
            }
        };
        let fd = sys(SOCKET, AF_INET, SOCK_STREAM, 0, 0);
        if fd < 0 {
            return Err(format!("cannot create a socket: {}", describe(fd)));
        }
        let mut sockaddr = [0u8; 16];
        sockaddr[0] = AF_INET as u8;
        sockaddr[2..4].copy_from_slice(&port.to_be_bytes());
        sockaddr[4..8].copy_from_slice(&address);
        let mut connection = Connection { fd: fd as usize, connected: false };
        sys(FCNTL, connection.fd, F_SETFL, O_NONBLOCK, 0);
        let result = sys(CONNECT, connection.fd, sockaddr.as_ptr() as usize, sockaddr.len(), 0);
        if result == 0 {
            connection.connected = true;
        } else if result != EINPROGRESS {
            return Err(format!("cannot connect to {host}:{port}: {}", describe(result)));
        }
        Ok(connection)
    }

    /// Whether the handshake has finished. `Err` means it failed.
    pub fn connected(&mut self) -> Result<bool, String> {
        if self.connected {
            return Ok(true);
        }
        let mut record = [0u8; 8];
        record[..4].copy_from_slice(&(self.fd as i32).to_le_bytes());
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
        Ok(self.connected)
    }

    pub fn send_all(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut sent = 0;
        while sent < bytes.len() {
            let n = sys(SEND, self.fd, bytes[sent..].as_ptr() as usize, bytes.len() - sent, MSG_NOSIGNAL);
            if n < 0 {
                return Err(format!("sending the request failed: {}", describe(n)));
            }
            if n == 0 {
                return Err(String::from("the server closed the connection"));
            }
            sent += n as usize;
        }
        Ok(())
    }

    pub fn recv(&mut self, buffer: &mut [u8]) -> Result<Recv, String> {
        let n = sys(RECV, self.fd, buffer.as_mut_ptr() as usize, buffer.len(), MSG_DONTWAIT);
        match n {
            0 => Ok(Recv::Closed),
            n if n > 0 => Ok(Recv::Data(n as usize)),
            -11 => Ok(Recv::Pending),
            // A reset after the server has said everything it wanted to is
            // reported as the end of the stream; the response parser decides
            // whether what arrived is complete.
            -104 => Ok(Recv::Closed),
            other => Err(format!("receiving failed: {}", describe(other))),
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        sys(CLOSE, self.fd, 0, 0, 0);
    }
}
