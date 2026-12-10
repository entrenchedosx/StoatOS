//! Network access for the browser when it runs inside the kernel (the
//! compatibility desktop). Only the isolated Ring 3 browser has a network
//! connection; this stub reports that instead of guessing.

use alloc::string::String;

#[allow(dead_code)] // constructed only by the Ring 3 implementation
pub enum Recv {
    Data(usize),
    Pending,
    Closed,
}

/// The compatibility desktop has no entropy service exposed here, so callers
/// fall back to a time-derived value. The isolated browser fills the buffer.
pub fn random(_bytes: &mut [u8]) -> bool {
    false
}

pub struct Connection;

pub fn resolve(_host: &str) -> Result<[u8; 4], String> {
    Err(String::from("networking is only available to the isolated Browser process"))
}

impl Connection {
    #[allow(dead_code)] // kept in step with the Ring 3 networking API
    pub fn begin(_host: &str, _port: u16, _secure: Option<&TlsContext>) -> Result<Connection, String> {
        Err(String::from("networking is only available to the isolated Browser process"))
    }

    pub fn begin_resolved(_host: &str, _port: u16, _secure: Option<&TlsContext>, _address: [u8; 4]) -> Result<Connection, String> {
        Err(String::from("networking is only available to the isolated Browser process"))
    }

    pub fn connected(&mut self) -> Result<bool, String> {
        Err(String::from("not connected"))
    }

    pub fn send_all(&mut self, _bytes: &[u8]) -> Result<(), String> {
        Err(String::from("not connected"))
    }

    pub fn recv(&mut self, _buffer: &mut [u8]) -> Result<Recv, String> {
        Err(String::from("not connected"))
    }
}

/// TLS settings. The compatibility desktop has no network, hence no TLS.
pub struct TlsContext;

impl TlsContext {
    pub fn roots_installed(&self) -> usize {
        0
    }

    pub fn load() -> Result<TlsContext, String> {
        Err(String::from("secure connections are only available to the isolated Browser process"))
    }
}
