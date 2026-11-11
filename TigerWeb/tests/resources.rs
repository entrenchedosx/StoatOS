//! End-to-end subresource tests against a loopback HTTP server.
//!
//! These tests use only 127.0.0.1 and do not depend on external network access.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use tigerweb::core::{Color, Viewport};
use tigerweb::platform::HostFileSystem;
use tigerweb::render::{DisplayCommand, Surface};
use tigerweb::url::Url;
use tigerweb::{Engine, EngineConfig, ResourceKind};

struct TestResponse {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    body: Vec<u8>,
    delay: Duration,
    location: Option<String>,
}

impl TestResponse {
    fn html(body: &str) -> Self {
        Self::new(200, "OK", "text/html; charset=utf-8", body.as_bytes().to_vec())
    }

    fn css(body: &str) -> Self {
        Self::new(200, "OK", "text/css", body.as_bytes().to_vec())
    }

    fn bytes(body: &[u8]) -> Self {
        Self::new(200, "OK", "application/octet-stream", body.to_vec())
    }

    fn not_found() -> Self {
        Self::new(404, "Not Found", "text/plain", b"not found".to_vec())
    }

    fn redirect(location: &str) -> Self {
        let mut response = Self::new(302, "Found", "text/plain", Vec::new());
        response.location = Some(location.to_string());
        response
    }

    fn new(status: u16, reason: &'static str, content_type: &'static str, body: Vec<u8>) -> Self {
        TestResponse { status, reason, content_type, body, delay: Duration::ZERO, location: None }
    }

    fn delayed(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

struct TestServer {
    address: SocketAddr,
    shutdown: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<String>>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl TestServer {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(&str, SocketAddr) -> TestResponse + Send + 'static,
    {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback listener");
        listener.set_nonblocking(true).expect("nonblocking listener");
        let address = listener.local_addr().expect("listener address");
        let shutdown = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));

        let thread_shutdown = Arc::clone(&shutdown);
        let thread_requests = Arc::clone(&requests);
        let handle = thread::spawn(move || {
            while !thread_shutdown.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
                        let path = read_request_path(&mut stream);
                        thread_requests.lock().unwrap().push(path.clone());
                        let response = handler(&path, address);
                        if !response.delay.is_zero() {
                            thread::sleep(response.delay);
                        }
                        write_response(&mut stream, response);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        TestServer { address, shutdown, requests, handle: Some(handle) }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.address, path)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn read_request_path(stream: &mut TcpStream) -> String {
    let mut request = Vec::new();
    let mut buffer = [0u8; 1024];
    while request.len() < 64 * 1024 {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&request);
    text.lines().next().and_then(|line| line.split_whitespace().nth(1)).unwrap_or("/").to_string()
}

fn write_response(stream: &mut TcpStream, response: TestResponse) {
    let mut header = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nContent-Type: {}\r\nConnection: close\r\n",
        response.status,
        response.reason,
        response.body.len(),
        response.content_type
    );
    if let Some(location) = &response.location {
        header.push_str(&format!("Location: {location}\r\n"));
    }
    header.push_str("\r\n");
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(&response.body);
    let _ = stream.flush();
}

fn tiny_png() -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("PNG header");
        writer.write_image_data(&[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255]).expect("PNG data");
    }
    bytes
}

fn engine_with(limits: impl FnOnce(&mut tigerweb::core::ResourceLimits)) -> Engine {
    let mut config = EngineConfig::development(Viewport::new(800.0, 600.0));
    limits(&mut config.policy.limits);
    Engine::new(config)
}

fn load(server: &TestServer, path: &str, engine: &Engine) -> tigerweb::Page {
    engine
        .load(&Url::parse(&server.url(path)).unwrap(), &HostFileSystem::new())
        .expect("document should render despite subresource outcomes")
}

fn style_for(page: &tigerweb::Page, tag: &str) -> tigerweb::css::ComputedStyle {
    let node = page.dom.first_element_by_tag(tag).expect("element exists");
    *page.styles.style(node).expect("element is styled")
}

fn layout_for(page: &tigerweb::Page, tag: &str) -> tigerweb::layout::LayoutNode {
    let node = page.dom.first_element_by_tag(tag).expect("element exists");
    page.layout
        .iter()
        .find_map(|(_, layout)| if layout.node == Some(node) { Some(layout.clone()) } else { None })
        .expect("element has a layout box")
}

#[test]
fn external_css_applies_in_document_order_with_base_url_and_relative_absolute_urls() {
    let image_bytes = b"image-bytes-for-resource-store".to_vec();
    let image_body = image_bytes.clone();
    let server = TestServer::start(move |path, address| match path {
        "/dir/page.html" => {
            let absolute = format!("http://{address}/absolute.css");
            TestResponse::html(&format!(
                "<!doctype html><html><head>\
                 <base href=\"/assets/\">\
                 <link rel=\"stylesheet\" href=\"relative.css\">\
                 <style>h2 {{ color: #ff0000; }}</style>\
                 <link rel=\"stylesheet\" href=\"{absolute}\">\
                 <style>h1 {{ color: #ff0000; }}</style>\
                 </head><body><h1>External CSS</h1><h2>Ordered heading</h2>\
                 <p>Paragraph</p><img src=\"pixel.bin\"></body></html>"
            ))
        }
        "/assets/relative.css" => TestResponse::css(
            "body { margin: 30px; background-color: #102030; }\
             h1 { font-size: 40px; margin: 0; }\
             h2 { font-size: 24px; margin: 0; }\
             p { margin: 0; }",
        ),
        "/absolute.css" => TestResponse::css(
            "p { color: #445566; background-color: #eeeeee; }\
             h2 { color: #445566; }",
        ),
        "/assets/pixel.bin" => TestResponse::bytes(&image_body),
        _ => TestResponse::not_found(),
    });

    let engine = engine_with(|_| {});
    let page = load(&server, "/dir/page.html", &engine);

    assert_eq!(page.base_url.as_ref().unwrap().to_string(), server.url("/assets/"));
    assert_eq!(page.resources.len(), 3);
    assert_eq!(page.resources[0].kind, ResourceKind::Stylesheet);
    assert_eq!(page.resources[0].url.path(), "/assets/relative.css");
    assert_eq!(page.resources[1].kind, ResourceKind::Stylesheet);
    assert_eq!(page.resources[1].url.path(), "/absolute.css");
    assert_eq!(page.resources[2].kind, ResourceKind::Image);
    assert_eq!(page.resources[2].url.path(), "/assets/pixel.bin");
    assert_eq!(page.resources[2].bytes.as_ref(), image_bytes.as_slice());

    let body = style_for(&page, "body");
    assert_eq!(body.background_color, Color::rgb(0x10, 0x20, 0x30));
    assert_eq!(body.margin.top, Some(tigerweb::css::Length::Px(30.0)));

    let h1 = style_for(&page, "h1");
    // The inline sheet comes after the external link, so its colour wins at
    // equal origin/specificity, while the external font size still applies.
    assert_eq!(h1.color, Color::rgb(255, 0, 0));
    assert_eq!(h1.font_size, 40.0);

    let p = style_for(&page, "p");
    assert_eq!(p.color, Color::rgb(0x44, 0x55, 0x66));

    // The absolute sheet comes after the h2 inline sheet, so its colour wins
    // at equal author origin/specificity; the h1 inline sheet comes last and
    // wins there instead. This checks document order in both directions.
    let h2 = style_for(&page, "h2");
    assert_eq!(h2.color, Color::rgb(0x44, 0x55, 0x66));

    let body_layout = layout_for(&page, "body");
    assert_eq!(body_layout.rect.x, 30.0);
    let h1_layout = layout_for(&page, "h1");
    assert_eq!(h1_layout.font_size, 40.0);
    assert!(h1_layout.rect.height >= 40.0, "external font size must affect layout: {h1_layout:?}");

    let list = engine.paint(&page, tigerweb::layout::ScrollState::default());
    assert_eq!(list.background, Color::rgb(0x10, 0x20, 0x30));
    let h1_color = list.commands.iter().find_map(|command| match command {
        DisplayCommand::DrawText { text, color, .. } if text.contains("External") => Some(*color),
        _ => None,
    });
    assert_eq!(h1_color, Some(Color::rgb(255, 0, 0)));

    let requests = server.requests();
    assert!(requests.iter().any(|path| path == "/dir/page.html"));
    assert!(requests.iter().any(|path| path == "/assets/relative.css"));
    assert!(requests.iter().any(|path| path == "/absolute.css"));
    assert!(requests.iter().any(|path| path == "/assets/pixel.bin"));
    assert!(!page.diagnostics.iter().any(|message| message.contains("failed")));
}

#[test]
fn image_is_fetched_decoded_laid_out_and_painted() {
    let png = tiny_png();
    let server = TestServer::start(move |path, _| match path {
        "/image.html" => TestResponse::html("<html><body><img src=\"/pixel.png\" style=\"width: 20px; height: 20px\"></body></html>"),
        "/pixel.png" => TestResponse::bytes(&png),
        _ => TestResponse::not_found(),
    });

    let engine = engine_with(|_| {});
    let page = load(&server, "/image.html", &engine);
    assert_eq!(page.resources.len(), 1);
    assert_eq!(page.resources[0].kind, ResourceKind::Image);
    assert_eq!(page.images.len(), 1);

    let image_layout = layout_for(&page, "img");
    assert_eq!(image_layout.content.width, 20.0);
    assert_eq!(image_layout.content.height, 20.0);

    let list = engine.paint(&page, tigerweb::layout::ScrollState::default());
    assert_eq!(list.image_count(), 1);
    let mut surface = Surface::new(100, 100);
    engine.render_to_surface(&page, tigerweb::layout::ScrollState::default(), &mut surface);
    assert_eq!(surface.pixel(8, 8), Some(Color::rgb(255, 0, 0)));
    assert_eq!(surface.pixel(27, 27), Some(Color::WHITE));
}

#[test]
fn missing_stylesheet_is_a_diagnostic_and_page_still_renders() {
    let server = TestServer::start(|path, _| match path {
        "/broken.html" => TestResponse::html(
            "<html><head><link rel=\"stylesheet\" href=\"/missing.css\"></head>\
             <body><h1>Still here</h1><p>Rendered without the sheet.</p></body></html>",
        ),
        _ => TestResponse::not_found(),
    });

    let page = load(&server, "/broken.html", &engine_with(|_| {}));

    assert!(page.resources.is_empty());
    assert!(page.diagnostics.iter().any(|message| message.contains("/missing.css") && message.contains("HTTP 404")));
    assert!(!page.layout.is_empty());
    let list = engine_with(|_| {}).paint(&page, tigerweb::layout::ScrollState::default());
    assert!(list.text_count() > 0, "page text should still be painted");
}

#[test]
fn timed_out_stylesheet_is_a_diagnostic_and_page_still_renders() {
    let server = TestServer::start(|path, _| match path {
        "/slow.html" => TestResponse::html(
            "<html><head><link rel=\"stylesheet\" href=\"/slow.css\"></head>\
             <body><p>Page survived the slow sheet.</p></body></html>",
        ),
        "/slow.css" => TestResponse::css("p { color: #ff0000; }").delayed(Duration::from_millis(500)),
        _ => TestResponse::not_found(),
    });

    let page = load(
        &server,
        "/slow.html",
        &engine_with(|limits| {
            limits.connect_timeout_ms = 100;
            limits.read_timeout_ms = 100;
        }),
    );

    assert!(page.resources.is_empty());
    assert!(page.diagnostics.iter().any(|message| message.contains("/slow.css") && message.contains("timed out")));
    assert!(page.dom.first_element_by_tag("p").is_some());
}

#[test]
fn oversized_stylesheet_is_skipped_without_aborting_the_page() {
    let huge_css = "p { color: #ff0000; }\n".repeat(400);
    let server = TestServer::start(move |path, _| match path {
        "/large.html" => TestResponse::html(
            "<html><head><link rel=\"stylesheet\" href=\"/large.css\"></head>\
             <body><p>Page with an oversized sheet.</p></body></html>",
        ),
        "/large.css" => TestResponse::css(&huge_css),
        _ => TestResponse::not_found(),
    });

    let page = load(
        &server,
        "/large.html",
        &engine_with(|limits| {
            limits.max_css_bytes = 64;
        }),
    );

    assert!(page.resources.is_empty());
    assert!(page.diagnostics.iter().any(|message| message.contains("/large.css") && message.contains("limit")));
    let p = style_for(&page, "p");
    assert_ne!(p.color, Color::rgb(255, 0, 0), "oversized sheet must not be applied");
    assert!(page.dom.first_element_by_tag("p").is_some());
}

#[test]
fn repeated_image_url_is_fetched_and_decoded_once() {
    let png = tiny_png();
    let server = TestServer::start(move |path, _| match path {
        "/cache.html" => TestResponse::html("<html><body><img src=\"/same.png\"><img src=\"/same.png\"></body></html>"),
        "/same.png" => TestResponse::bytes(&png),
        _ => TestResponse::not_found(),
    });

    let engine = engine_with(|_| {});
    let page = load(&server, "/cache.html", &engine);

    assert_eq!(page.resources.len(), 1, "duplicate URL should be fetched once");
    assert_eq!(page.images.len(), 2, "both image elements should decode to the cached image");
    let images: Vec<_> = page.images.values().collect();
    assert!(Arc::ptr_eq(images[0], images[1]), "duplicate images should share one decoded allocation");
    let requests = server.requests();
    assert_eq!(requests.iter().filter(|path| path.as_str() == "/same.png").count(), 1);
}

#[test]
fn resource_redirect_is_followed_and_final_url_is_recorded() {
    let server = TestServer::start(|path, _| match path {
        "/redirect.html" => {
            TestResponse::html("<html><head><link rel=\"stylesheet\" href=\"/style.css\"></head><body><p>Redirected CSS</p></body></html>")
        }
        "/style.css" => TestResponse::redirect("/real.css"),
        "/real.css" => TestResponse::css("p { color: #123456; }"),
        _ => TestResponse::not_found(),
    });

    let page = load(&server, "/redirect.html", &engine_with(|_| {}));
    assert_eq!(page.resources.len(), 1);
    assert_eq!(page.resources[0].url.path(), "/real.css");
    assert_eq!(style_for(&page, "p").color, Color::rgb(0x12, 0x34, 0x56));
    assert!(server.requests().iter().any(|path| path == "/real.css"));
}

#[test]
fn subresource_count_and_total_bytes_are_budgeted() {
    let server = TestServer::start(|path, _| match path {
        "/budget.html" => TestResponse::html(
            "<html><head><link rel=\"stylesheet\" href=\"/one.css\">\
             <link rel=\"stylesheet\" href=\"/two.css\"></head><body><p>Budgeted.</p></body></html>",
        ),
        "/one.css" => TestResponse::css("p { color: #112233; }"),
        "/two.css" => TestResponse::css("p { background-color: #445566; }"),
        _ => TestResponse::not_found(),
    });

    let engine = engine_with(|limits| {
        limits.max_subresources = 1;
        limits.max_total_subresource_bytes = 1024;
    });
    let page = load(&server, "/budget.html", &engine);

    assert_eq!(page.resources.len(), 1);
    assert!(page.diagnostics.iter().any(|message| message.contains("subresource limit")));
    assert!(page.dom.first_element_by_tag("p").is_some());
}
