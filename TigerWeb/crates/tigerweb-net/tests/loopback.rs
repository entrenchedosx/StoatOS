//! Real socket test: HTTP/1.1 over a loopback TCP listener.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

use tigerweb_net::HttpClient;
use tigerweb_security::Policy;

#[test]
fn fetches_over_a_real_loopback_socket() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    let (requests, received) = mpsc::channel();

    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept");
        socket.set_read_timeout(Some(Duration::from_secs(5))).expect("read timeout");
        let mut request = Vec::new();
        let mut buffer = [0u8; 512];
        loop {
            let read = socket.read(&mut buffer).expect("read request");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        requests.send(String::from_utf8_lossy(&request).into_owned()).expect("send request");

        let body = b"<h1>loopback</h1>";
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .expect("headers");
        socket.write_all(body).expect("body");
        socket.flush().expect("flush");
    });

    let client = HttpClient::new(Policy::host_development());
    let response = client.fetch(&format!("http://127.0.0.1:{}/hello?x=1", address.port())).expect("fetch loopback");
    assert_eq!(response.status, 200);
    assert_eq!(response.reason, "OK");
    assert_eq!(response.body, b"<h1>loopback</h1>");
    assert!(response.is_html());
    assert_eq!(response.content_type.as_ref().map(|kind| kind.mime.as_str()), Some("text/html"));

    let request = received.recv_timeout(Duration::from_secs(5)).expect("request line");
    assert!(request.starts_with("GET /hello?x=1 HTTP/1.1\r\n"), "unexpected request: {request}");
    assert!(request.to_ascii_lowercase().contains(&format!("host: 127.0.0.1:{}", address.port())));
    assert!(request.to_ascii_lowercase().contains("connection: close"));

    server.join().expect("server thread");
}
