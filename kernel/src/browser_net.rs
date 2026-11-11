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

pub struct Connection;

impl Connection {
    pub fn begin(_host: &str, _port: u16) -> Result<Connection, String> {
        Err(String::from("networking is only available to the isolated Tiger Browser process"))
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
