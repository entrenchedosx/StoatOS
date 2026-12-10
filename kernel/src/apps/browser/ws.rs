//! The WebSocket protocol (RFC 6455) used by the browser.
//!
//! Nothing here performs I/O. The browser owns the TCP/TLS connection and calls
//! these functions to build the opening handshake, mask outgoing frames and
//! decode the server's frames. The content process never sees a socket: it
//! sends and receives messages over the existing validated line protocol.
//!
//! Supported: text and binary messages, fragmented messages, ping/pong and the
//! closing handshake. Bounds: one message is at most [`MAX_MESSAGE`] bytes and
//! the decode buffer is at most [`MAX_BUFFER`]. A server frame is never masked,
//! as the specification requires; a masked server frame fails the connection.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// Largest message (after reassembly) the browser delivers to a page.
pub const MAX_MESSAGE: usize = 1024 * 1024;
/// Largest undecoded byte buffer, so a hostile peer cannot grow it without end.
pub const MAX_BUFFER: usize = MAX_MESSAGE * 2;
/// The fixed GUID from RFC 6455 section 1.3.
pub const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub const OP_CONT: u8 = 0x0;
pub const OP_TEXT: u8 = 0x1;
pub const OP_BINARY: u8 = 0x2;
pub const OP_CLOSE: u8 = 0x8;
pub const OP_PING: u8 = 0x9;
pub const OP_PONG: u8 = 0xA;

/// SHA-1. The handshake needs it and the browser has no other user for a full
/// cryptographic hash beyond SHA-256, which is a different construction.
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut message = Vec::with_capacity(data.len() + 72);
    message.extend_from_slice(data);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in message.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard padded base64, used for `Sec-WebSocket-Key` and its accept value.
pub fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let a = chunk[0] as u32;
        let b = chunk.get(1).copied().unwrap_or(0) as u32;
        let c = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (a << 16) | (b << 8) | c;
        out.push(BASE64[(n >> 18) as usize & 63] as char);
        out.push(BASE64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { BASE64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { BASE64[n as usize & 63] as char } else { '=' });
    }
    out
}

/// `base64(SHA1(client_key + GUID))`, the value a valid server must echo.
pub fn accept_key(client_key: &str) -> String {
    let mut input = Vec::with_capacity(client_key.len() + GUID.len());
    input.extend_from_slice(client_key.as_bytes());
    input.extend_from_slice(GUID.as_bytes());
    base64(&sha1(&input))
}

/// Encodes one masked client frame. Control frames must not be fragmented.
pub fn encode(opcode: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | (opcode & 0x0F));
    let len = payload.len();
    if len < 126 {
        out.push(0x80 | len as u8);
    } else if len <= u16::MAX as usize {
        out.push(0x80 | 126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(0x80 | 127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(&mask);
    for (i, byte) in payload.iter().enumerate() {
        out.push(byte ^ mask[i % 4]);
    }
    out
}

/// One complete data or control message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub opcode: u8,
    pub payload: Vec<u8>,
}

impl Message {
    pub fn is_control(&self) -> bool {
        self.opcode & 0x8 != 0
    }

    pub fn close_code(&self) -> Option<u16> {
        if self.opcode != OP_CLOSE || self.payload.len() < 2 {
            return None;
        }
        Some(u16::from_be_bytes([self.payload[0], self.payload[1]]))
    }
}

/// Incremental decoder for server frames. It is strict about masking and
/// fragmentation and returns every complete message in the order it arrived.
pub struct Decoder {
    buffer: Vec<u8>,
    /// `Some((opcode, payload))` while a fragmented data message is open.
    partial: Option<(u8, Vec<u8>)>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder { buffer: Vec::new(), partial: None }
    }

    /// Adds bytes and returns every message that became complete. Partial
    /// frames stay buffered. An error is fatal for the connection.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Message>, String> {
        if self.buffer.len().saturating_add(bytes.len()) > MAX_BUFFER {
            return Err(String::from("a WebSocket frame exceeded the receive buffer"));
        }
        self.buffer.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            let Some((message, used)) = self.parse_one()? else { break };
            self.buffer.drain(..used);
            if let Some(message) = message {
                out.push(message);
            }
        }
        Ok(out)
    }

    /// Parses one frame. Returns `None` for an incomplete frame, otherwise the
    /// optional reassembled message and the bytes consumed.
    fn parse_one(&mut self) -> Result<Option<(Option<Message>, usize)>, String> {
        let data = &self.buffer;
        if data.len() < 2 {
            return Ok(None);
        }
        let (fin, rsv, opcode) = (data[0] & 0x80 != 0, data[0] & 0x70, data[0] & 0x0F);
        if rsv != 0 {
            return Err(String::from("a WebSocket extension bit was set without a negotiated extension"));
        }
        let masked = data[1] & 0x80 != 0;
        if masked {
            return Err(String::from("a server must not mask WebSocket frames"));
        }
        let short = data[1] & 0x7F;
        let (len, mut at) = match short {
            126 => {
                if data.len() < 4 {
                    return Ok(None);
                }
                (u16::from_be_bytes([data[2], data[3]]) as usize, 4)
            }
            127 => {
                if data.len() < 10 {
                    return Ok(None);
                }
                let mut value = 0u64;
                for byte in &data[2..10] {
                    value = (value << 8) | *byte as u64;
                }
                if value > MAX_MESSAGE as u64 {
                    return Err(format!("a WebSocket message exceeded {MAX_MESSAGE} bytes"));
                }
                (value as usize, 10)
            }
            other => (other as usize, 2),
        };
        if opcode & 0x8 != 0 && (!fin || len > 125) {
            return Err(String::from("a control frame was fragmented or too large"));
        }
        if opcode > OP_PONG {
            return Err(String::from("a WebSocket frame used an unknown opcode"));
        }
        if data.len() < at + len {
            return Ok(None);
        }
        let payload = data[at..at + len].to_vec();
        at += len;
        match opcode {
            OP_TEXT | OP_BINARY => {
                if self.partial.is_some() {
                    return Err(String::from("a new data frame started inside a fragmented message"));
                }
                if fin {
                    if opcode == OP_TEXT && core::str::from_utf8(&payload).is_err() {
                        return Err(String::from("a text message was not valid UTF-8"));
                    }
                    Ok(Some((Some(Message { opcode, payload }), at)))
                } else {
                    self.partial = Some((opcode, payload));
                    Ok(Some((None, at)))
                }
            }
            OP_CONT => {
                let Some((opcode, mut message)) = self.partial.take() else {
                    return Err(String::from("a continuation frame had no message to continue"));
                };
                if message.len().saturating_add(payload.len()) > MAX_MESSAGE {
                    return Err(format!("a WebSocket message exceeded {MAX_MESSAGE} bytes"));
                }
                message.extend_from_slice(&payload);
                if fin {
                    if opcode == OP_TEXT && core::str::from_utf8(&message).is_err() {
                        return Err(String::from("a text message was not valid UTF-8"));
                    }
                    Ok(Some((Some(Message { opcode, payload: message }), at)))
                } else {
                    self.partial = Some((opcode, message));
                    Ok(Some((None, at)))
                }
            }
            OP_PING | OP_PONG | OP_CLOSE => {
                if opcode == OP_CLOSE {
                    if payload.len() == 1 {
                        return Err(String::from("a close frame had a one-byte payload"));
                    }
                    if payload.len() >= 2 {
                        let code = u16::from_be_bytes([payload[0], payload[1]]);
                        let valid = matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999);
                        if !valid {
                            return Err(String::from("a close frame used a reserved status code"));
                        }
                        if core::str::from_utf8(&payload[2..]).is_err() {
                            return Err(String::from("a close reason was not valid UTF-8"));
                        }
                    }
                }
                Ok(Some((Some(Message { opcode, payload }), at)))
            }
            _ => Err(String::from("a WebSocket frame used an unknown opcode")),
        }
    }
}

/// Builds the HTTP/1.1 opening handshake. `path` is the origin-form target
/// (path and query) and `host` may include a non-default port.
pub fn handshake_request(host: &str, path: &str, key: &str, origin: &str, protocols: &[String], cookie: &str) -> Vec<u8> {
    let mut request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nOrigin: {origin}\r\nUser-Agent: Mozilla/5.0 (StoatOS; x86_64) StoatBrowser/1.0\r\n"
    );
    if !protocols.is_empty() {
        request.push_str("Sec-WebSocket-Protocol: ");
        request.push_str(&protocols.join(", "));
        request.push_str("\r\n");
    }
    if !cookie.is_empty() {
        request.push_str("Cookie: ");
        request.push_str(cookie);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    request.into_bytes()
}

/// Head of a successful handshake, as the browser needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Open {
    pub protocol: String,
    pub leftover: Vec<u8>,
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        if key.trim().eq_ignore_ascii_case(name) {
            Some(value.trim())
        } else {
            None
        }
    })
}

/// Validates a 101 response. `requested` lists the protocols the page offered;
/// the server may pick one of them or none, never anything else. Bytes after
/// the header terminator are returned for the frame decoder because a server
/// may send a message immediately with its handshake.
pub fn handshake_response(head: &[u8], key: &str, requested: &[String]) -> Result<Open, String> {
    let end = head.windows(4).position(|window| window == b"\r\n\r\n").ok_or_else(|| String::from("the handshake was incomplete"))?;
    let text = core::str::from_utf8(&head[..end]).map_err(|_| String::from("the handshake was not valid text"))?;
    let status = text.lines().next().unwrap_or("");
    let mut parts = status.split_whitespace();
    let version = parts.next().unwrap_or("");
    let code = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/1.") || code != "101" {
        return Err(format!("the WebSocket upgrade was refused ({status})"));
    }
    let upgrade = header(text, "upgrade").unwrap_or("");
    if !upgrade.eq_ignore_ascii_case("websocket") {
        return Err(String::from("the response did not upgrade to WebSocket"));
    }
    let connection = header(text, "connection").unwrap_or("");
    if !connection.split(',').any(|token| token.trim().eq_ignore_ascii_case("upgrade")) {
        return Err(String::from("the response did not carry Connection: Upgrade"));
    }
    let accept = header(text, "sec-websocket-accept").unwrap_or("");
    if accept != accept_key(key) {
        return Err(String::from("the WebSocket accept value did not match the key"));
    }
    let protocol = header(text, "sec-websocket-protocol").unwrap_or("").to_string();
    if !protocol.is_empty() && !requested.iter().any(|value| value == &protocol) {
        return Err(format!("the server selected an unrequested subprotocol: {protocol}"));
    }
    Ok(Open { protocol, leftover: head[end + 4..].to_vec() })
}

/// Fills a fixed buffer from a deterministic source. The caller supplies bytes
/// from the kernel generator; tests use a fixed mask.
pub fn mask_from(bytes: &[u8; 4]) -> [u8; 4] {
    *bytes
}

/// A close frame payload with the status code and an optional short reason.
pub fn close_payload(code: u16, reason: &str) -> Vec<u8> {
    let reason = reason.as_bytes();
    let keep = reason.len().min(123);
    let mut payload = vec![0u8; 2 + keep];
    payload[..2].copy_from_slice(&code.to_be_bytes());
    payload[2..].copy_from_slice(&reason[..keep]);
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_the_reference_vectors() {
        assert_eq!(
            sha1(b""),
            [0xda, 0x39, 0xa3, 0xee, 0x5e, 0x6b, 0x4b, 0x0d, 0x32, 0x55, 0xbf, 0xef, 0x95, 0x60, 0x18, 0x90, 0xaf, 0xd8, 0x07, 0x09]
        );
        assert_eq!(
            sha1(b"abc"),
            [0xa9, 0x99, 0x3e, 0x36, 0x47, 0x06, 0x81, 0x6a, 0xba, 0x3e, 0x25, 0x71, 0x78, 0x50, 0xc2, 0x6c, 0x9c, 0xd0, 0xd8, 0x9d]
        );
        let long = [b'a'; 1000];
        assert_eq!(sha1(&long).len(), 20);
    }

    #[test]
    fn base64_pads_correctly() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0x00, 0x7f]), "/wB/");
    }

    #[test]
    fn accept_key_matches_rfc6455() {
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn client_frames_are_masked_and_length_encoded() {
        let mask = [0x11, 0x22, 0x33, 0x44];
        let frame = encode(OP_TEXT, b"Hello", mask);
        assert_eq!(frame[0], 0x81);
        assert_eq!(frame[1], 0x80 | 5);
        assert_eq!(&frame[2..6], &mask);
        assert_eq!(frame[6], b'H' ^ mask[0]);
        let long = vec![0u8; 200];
        let frame = encode(OP_BINARY, &long, mask);
        assert_eq!(frame[1], 0x80 | 126);
        assert_eq!(u16::from_be_bytes([frame[2], frame[3]]), 200);
        let huge = vec![0u8; 70_000];
        let frame = encode(OP_BINARY, &huge, mask);
        assert_eq!(frame[1], 0x80 | 127);
        assert_eq!(frame.len(), 14 + 70_000);
    }

    #[test]
    fn decoder_reassembles_messages_and_control_frames() {
        let mut decoder = Decoder::new();
        // Unmasked server text "Hello" in one frame.
        let mut bytes = vec![0x81, 5];
        bytes.extend_from_slice(b"Hello");
        // Fragmented text "Hel" + "lo" with an interleaved ping.
        bytes.extend_from_slice(&[0x01, 3, b'H', b'e', b'l']);
        bytes.extend_from_slice(&[0x89, 2, b'h', b'i']);
        bytes.extend_from_slice(&[0x80, 2, b'l', b'o']);
        let messages = decoder.feed(&bytes).expect("decode");
        assert_eq!(messages[0], Message { opcode: OP_TEXT, payload: b"Hello".to_vec() });
        assert_eq!(messages[1], Message { opcode: OP_PING, payload: b"hi".to_vec() });
        assert_eq!(messages[2], Message { opcode: OP_TEXT, payload: b"Hello".to_vec() });
    }

    #[test]
    fn decoder_waits_for_partial_frames() {
        let mut decoder = Decoder::new();
        assert!(decoder.feed(&[0x81]).expect("prefix").is_empty());
        assert!(decoder.feed(&[5, b'H']).expect("part").is_empty());
        let messages = decoder.feed(b"ello").expect("done");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].payload, b"Hello");
    }

    #[test]
    fn decoder_rejects_masked_frames_unknown_opcodes_and_bad_utf8() {
        let mut masked = Decoder::new();
        assert!(masked.feed(&[0x81, 0x80, 1, 2, 3, 4]).is_err());
        let mut unknown = Decoder::new();
        assert!(unknown.feed(&[0x83, 0]).is_err());
        let mut bad = Decoder::new();
        assert!(bad.feed(&[0x81, 2, 0xc3, 0x28]).is_err());
        let mut control = Decoder::new();
        assert!(control.feed(&[0x09, 0]).is_err(), "fragmented ping must fail");
    }

    #[test]
    fn decoder_enforces_the_message_bound() {
        let mut decoder = Decoder::new();
        let mut head = vec![0x82, 127];
        head.extend_from_slice(&((MAX_MESSAGE as u64) + 1).to_be_bytes());
        assert!(decoder.feed(&head).is_err());
    }

    #[test]
    fn close_codes_are_reported_and_validated() {
        let mut decoder = Decoder::new();
        let messages = decoder.feed(&[0x88, 2, 0x03, 0xe8]).expect("close");
        assert_eq!(messages[0].close_code(), Some(1000));
        let mut bad = Decoder::new();
        assert!(bad.feed(&[0x88, 2, 0x03, 0xed]).is_err(), "1005 is reserved");
        assert_eq!(close_payload(1000, "bye"), vec![0x03, 0xe8, b'b', b'y', b'e']);
    }

    #[test]
    fn handshake_request_has_the_required_headers() {
        let request = handshake_request(
            "example.com",
            "/chat?room=1",
            "dGhlIHNhbXBsZSBub25jZQ==",
            "https://example.com",
            &[String::from("chat"), String::from("superchat")],
            "a=b",
        );
        let text = core::str::from_utf8(&request).expect("text");
        assert!(text.starts_with("GET /chat?room=1 HTTP/1.1\r\n"));
        assert!(text.contains("Host: example.com\r\n"));
        assert!(text.contains("Upgrade: websocket\r\n"));
        assert!(text.contains("Sec-WebSocket-Version: 13\r\n"));
        assert!(text.contains("Sec-WebSocket-Protocol: chat, superchat\r\n"));
        assert!(text.contains("Cookie: a=b\r\n"));
        assert!(text.ends_with("\r\n\r\n"));
    }

    #[test]
    fn handshake_response_validates_the_accept_value_and_protocol() {
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        let head = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\nSec-WebSocket-Protocol: chat\r\n\r\nhello",
            accept_key(key)
        );
        let open = handshake_response(head.as_bytes(), key, &[String::from("chat")]).expect("open");
        assert_eq!(open.protocol, "chat");
        assert_eq!(open.leftover, b"hello");
        let refused = "HTTP/1.1 403 Forbidden\r\n\r\n";
        assert!(handshake_response(refused.as_bytes(), key, &[]).is_err());
        let wrong =
            format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: nope\r\n\r\n");
        assert!(handshake_response(wrong.as_bytes(), key, &[]).is_err());
        let protocol = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\nSec-WebSocket-Protocol: other\r\n\r\n",
            accept_key(key)
        );
        assert!(handshake_response(protocol.as_bytes(), key, &[String::from("chat")]).is_err());
    }
}
