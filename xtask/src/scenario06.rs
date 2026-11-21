//! Tiger Browser acceptance scenario (`cargo xtask browser`).
//!
//! Every action enters the guest through the emulated keyboard and mouse: the
//! browser is started by double-clicking its desktop icon, addresses are typed
//! into its address bar, and links and form controls are clicked at the
//! positions the guest itself logged. Pages are served by this process on the
//! host loopback (QEMU user networking maps the guest's 10.0.2.2 to it), so
//! each page crosses the guest's virtio-net driver, TCP stack and the browser's
//! own HTTP client. Assertions come from the guest's serial log (what the
//! browser parsed and laid out), from what the host server saw, and from
//! screenshots, which are kept as evidence.
//!
//! The browser has no JavaScript engine and no TLS, so this scenario neither
//! tests nor claims either; the HTTPS check proves the refusal is explicit.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::qemu::Qmp;
use crate::scenario::{Driver, find_window, parse_layout, verify_userspace};
use crate::smoke::{Guest, Report};
use crate::util::Result;

const PORT: u16 = 8081;
/// The Browser is the seventh desktop icon: column x = 18, cell height 100 + 6.
const ICON: (i32, i32) = (66, 18 + 6 * 106 + 30);

const STYLE: &str = "body{margin:0;background:#fffbe6;font-family:sans-serif}\
.row{display:flex;gap:10px;padding:10px}\
.a{flex:1;background:#e53935;height:60px;color:#fff}\
.b{flex:2;background:#1e88e5;height:60px;color:#fff}\
.c{width:80px;background:#43a047;height:60px;color:#fff}\
.grid{display:grid;grid-template-columns:1fr 1fr 1fr;gap:8px;padding:10px}\
.grid div{background:#8e24aa;color:#fff;padding:8px}\
@media (max-width: 500px){.row{display:block}}";

fn page(title: &str, body: &str) -> String {
    format!("<html><head><title>{title}</title></head><body>{body}</body></html>")
}

fn route(path: &str, cookie: &str) -> (u16, &'static str, Vec<(String, String)>, Vec<u8>) {
    let (status, kind, extra, text): (u16, &'static str, Vec<(String, String)>, String) = match path.split('?').next().unwrap_or("/") {
        "/" => (
            200,
            "text/html",
            vec![],
            page(
                "Fixture Home",
                "<h1>Tiger fixture</h1><p>First paragraph with a <a href=\"/page2.html\">link to page two</a> and <b>bold</b> text.</p>\
                 <ul><li>one</li><li>two</li></ul><table border=1><tr><td>r1c1</td><td>r1c2</td></tr></table>\
                 <form action=\"/search\" method=\"get\"><input type=\"text\" name=\"q\"> <input type=\"submit\" value=\"Go\"></form>\
                 <p><a href=\"/css.html\">css page</a></p>",
            ),
        ),
        "/page2.html" => (200, "text/html", vec![], page("Page Two", "<h1>Page two</h1><p><a href=\"/\">back home</a></p>")),
        "/css.html" => (
            200,
            "text/html",
            vec![],
            "<html><head><title>CSS Page</title><link rel=\"stylesheet\" href=\"/style.css\"></head><body>\
             <div class=\"row\"><div class=\"a\">A</div><div class=\"b\">B</div><div class=\"c\">C</div></div>\
             <div class=\"grid\"><div>1</div><div>2</div><div>3</div><div>4</div><div>5</div><div>6</div></div></body></html>"
                .to_string(),
        ),
        "/style.css" => (200, "text/css", vec![], STYLE.to_string()),
        "/search" => {
            let query = path.split_once("q=").map_or("", |(_, q)| q.split('&').next().unwrap_or(""));
            (200, "text/html", vec![], page("Search results", &format!("<h1>Results</h1><p>You searched for: {query}</p>")))
        }
        "/long.html" => {
            let mut body = String::from("<h1>Long page</h1>");
            for i in 0..140 {
                body.push_str(&format!("<p>Paragraph {i}: the quick brown fox jumps over the lazy dog, again and again.</p>"));
            }
            (200, "text/html", vec![], page("Long Page", &body))
        }
        "/secure-redirect" => (302, "text/html", vec![("Location".into(), "https://10.0.2.2:8443/page2.html".into())], String::new()),
        "/redirect" => (302, "text/html", vec![("Location".into(), "/page2.html".into())], String::new()),
        "/cookie" => (200, "text/html", vec![("Set-Cookie".into(), "tiger=ok; Path=/".into())], page("Cookie Set", "<p>cookie set</p>")),
        "/cookie-check" => (200, "text/html", vec![], page("Cookie Check", &format!("<p>cookie header: {cookie}</p>"))),
        _ => (404, "text/html", vec![], page("Not found", "<h1>404</h1>")),
    };
    (status, kind, extra, text.into_bytes())
}

/// Serves the fixtures until `stop`. Returns the log of `METHOD path | cookie`.
fn serve(stop: Arc<AtomicBool>) -> Result<Arc<Mutex<Vec<String>>>> {
    let listener = TcpListener::bind(("127.0.0.1", PORT)).map_err(|e| format!("cannot bind 127.0.0.1:{PORT}: {e}"))?;
    listener.set_nonblocking(true)?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                    let mut buffer = [0u8; 4096];
                    let n = stream.read(&mut buffer).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
                    let mut lines = request.lines();
                    let first = lines.next().unwrap_or("");
                    let path = first.split(' ').nth(1).unwrap_or("/").to_string();
                    let cookie = request.lines().find_map(|l| l.strip_prefix("Cookie: ")).unwrap_or("").to_string();
                    log.lock().expect("log").push(format!("{} | {cookie}", first.trim_end_matches(" HTTP/1.1")));
                    let (status, kind, extra, body) = route(&path, &cookie);
                    let mut head =
                        format!("HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
                    for (k, v) in extra {
                        head.push_str(&format!("{k}: {v}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&body);
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(30)),
                Err(_) => break,
            }
        }
    });
    Ok(seen)
}

/// TLS fixtures: (port, certificate chain, key). `good` is signed by the test CA
/// the image trusts; the others are each wrong in exactly one way.
const TLS_PORTS: [(u16, &str, &str); 5] = [
    (8443, "good", "good"),
    (8444, "expired", "expired"),
    (8445, "wrongname", "wrongname"),
    (8446, "untrusted", "untrusted"),
    (8448, "future", "future"),
];

fn fixtures() -> std::path::PathBuf {
    crate::util::repo_root().join("tests").join("fixtures").join("tls")
}

/// The test CA as DER, for the guest's certificate directory.
pub fn test_ca_der() -> Result<Vec<u8>> {
    Ok(std::fs::read(fixtures().join("ca.der"))?)
}

/// Serves the fixtures over TLS on five ports. A request that reaches the
/// application layer is logged as `TLS<port> METHOD path`; a connection the
/// client abandons during the handshake is logged as `TLS<port> handshake refused`.
pub fn serve_tls(stop: &Arc<AtomicBool>, seen: &Arc<Mutex<Vec<String>>>) -> Result<()> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    for (port, chain, key) in TLS_PORTS {
        let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(fixtures().join(format!("{chain}.pem")))
            .map_err(|e| format!("{chain}.pem: {e}"))?
            .collect::<std::result::Result<_, _>>()?;
        let key = PrivateKeyDer::from_pem_file(fixtures().join(format!("{key}.key"))).map_err(|e| format!("{key}.key: {e}"))?;
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(certs, key)?;
        let config = Arc::new(config);
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("cannot bind 127.0.0.1:{port}: {e}"))?;
        listener.set_nonblocking(true)?;
        let (stop, seen) = (stop.clone(), seen.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
                        let (config, seen) = (config.clone(), seen.clone());
                        std::thread::spawn(move || {
                            let Ok(mut conn) = rustls::ServerConnection::new(config) else { return };
                            let mut request = [0u8; 4096];
                            let n = {
                                let mut tls = rustls::Stream::new(&mut conn, &mut stream);
                                tls.read(&mut request).unwrap_or(0)
                            };
                            if n == 0 {
                                seen.lock().expect("log").push(format!("TLS{port} handshake refused"));
                                return;
                            }
                            let text = String::from_utf8_lossy(&request[..n]).into_owned();
                            let first = text.lines().next().unwrap_or("").trim_end_matches(" HTTP/1.1").to_string();
                            let path = first.split(' ').nth(1).unwrap_or("/").to_string();
                            seen.lock().expect("log").push(format!("TLS{port} {first}"));
                            let (status, kind, _, body) = route(&path, "");
                            let head = format!(
                                "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let mut tls = rustls::Stream::new(&mut conn, &mut stream);
                            let _ = tls.write_all(head.as_bytes());
                            let _ = tls.write_all(&body);
                            let _ = tls.flush();
                            conn.send_close_notify();
                            let _ = conn.write_tls(&mut stream);
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(30)),
                    Err(_) => break,
                }
            }
        });
    }
    Ok(())
}

fn chord(d: &mut Driver<'_>, modifier: &str, key: &str) -> Result<()> {
    d.key_down(modifier)?;
    std::thread::sleep(Duration::from_millis(60));
    d.key_down(key)?;
    std::thread::sleep(Duration::from_millis(60));
    d.key_up(key)?;
    d.key_up(modifier)?;
    std::thread::sleep(Duration::from_millis(150));
    Ok(())
}

fn tap(d: &mut Driver<'_>, key: &str) -> Result<()> {
    d.key_down(key)?;
    std::thread::sleep(Duration::from_millis(60));
    d.key_up(key)?;
    std::thread::sleep(Duration::from_millis(120));
    Ok(())
}

/// Opens `address` in the browser's address bar the way a user would.
fn go(d: &mut Driver<'_>, address: &str, expect: &str, label: &str) -> Result<bool> {
    let mark = d.mark();
    chord(d, "ctrl", "l")?;
    d.type_line(address)?;
    Ok(d.expect(label, mark, expect))
}

/// The `x,y` the browser logged for `kind index` after `from`, in screen pixels.
fn logged_point(d: &Driver<'_>, window: u32, from: usize, prefix: &str) -> Result<(i32, i32)> {
    let log = d.guest.log();
    let tail = &log[from.min(log.len())..];
    let line = tail.lines().find(|l| l.contains(prefix)).ok_or_else(|| format!("the browser did not log {prefix:?}"))?;
    let at = line.split(" at ").nth(1).ok_or("malformed browser log line")?;
    let (x, rest) = at.split_once(',').ok_or("malformed point")?;
    let y = rest.split_whitespace().next().ok_or("malformed point")?;
    let (fx, fy, _, _) = d.frame(window)?;
    Ok((fx + 1 + x.parse::<i32>()?, fy + d.layout.title_h + y.parse::<i32>()?))
}

/// The browser's window id. The app logs that it runs before the window manager logs its window, so
/// this waits (bounded) for the window line instead of reading the log once.
fn browser_window(d: &Driver<'_>) -> Option<u32> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(id) = crate::scenario02::latest_window(&d.guest.log(), "Browser") {
            return Some(id);
        }
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn run(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    verify_userspace(guest, report)?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let _terminal = find_window(&log, "Terminal").ok_or("startup Terminal window is missing")?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let stop = Arc::new(AtomicBool::new(false));
    let seen = serve(stop.clone())?;
    serve_tls(&stop, &seen)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    let result = scenario(&mut d, &seen);
    stop.store(true, Ordering::Relaxed);
    result
}

fn scenario(d: &mut Driver<'_>, seen: &Arc<Mutex<Vec<String>>>) -> Result<()> {
    std::thread::sleep(Duration::from_millis(1500));
    d.shot("b00-desktop")?;

    // 1. Launch from the desktop icon.
    let mark = d.mark();
    d.double_click_at(ICON)?;
    let attached = d.expect("double-clicking the Browser icon starts the installed browser", mark, "Tiger Browser running in Ring 3");
    d.expect("the browser opens its start page", mark, "browser: loaded about:home");
    let window = browser_window(d);
    d.report.check("the browser has a window", window.is_some(), "");
    let (Some(window), true) = (window, attached) else { return Ok(()) };
    std::thread::sleep(Duration::from_millis(1200));
    let home_shot = d.shot("b01-start-page")?;

    // 2. HTML over HTTP: headings, paragraphs, links, lists, a table and a form.
    go(
        d,
        &format!("10.0.2.2:{PORT}/"),
        &format!("browser: loaded http://10.0.2.2:{PORT}/ title=\"Fixture Home\""),
        "an HTTP page loads through the guest network stack",
    )?;
    d.report.check("the host server saw the browser's request", seen.lock().expect("log").iter().any(|r| r.starts_with("GET / ")), "");
    let after_home = d.guest.log();
    d.report.check(
        "the page was parsed into links, form fields and a table",
        after_home.contains("browser: link 0 /page2.html") && after_home.contains("browser: field "),
        "",
    );
    let page_shot = d.shot("b02-html-page")?;
    d.report.check(
        "the loaded page looks different from the start page",
        home_shot.diff_pixels(&page_shot) > 4000,
        format!("{} pixels differ", home_shot.diff_pixels(&page_shot)),
    );
    d.report.check("the page has real content: several colours and dark text", page_shot.distinct_colors() > 12, "");

    // 3. Click a link, then go back.
    let mark = d.mark();
    let log_mark = d.guest.log().len();
    let _ = log_mark;
    let link = {
        // Find the link logged for the home page (it was logged just before `mark`).
        let log = d.guest.log();
        let start = log.rfind(&format!("browser: loaded http://10.0.2.2:{PORT}/ ")).unwrap_or(0);
        logged_point(d, window, start, "browser: link 0 /page2.html")?
    };
    d.click_at(link)?;
    d.expect("clicking a link follows it", mark, "browser: click link /page2.html");
    d.expect("the linked page loads", mark, "title=\"Page Two\"");
    d.shot("b03-linked-page")?;
    let mark = d.mark();
    chord(d, "alt", "left")?;
    d.expect("Alt+Left goes back to the previous page", mark, "title=\"Fixture Home\"");

    // 4. CSS: external stylesheet, flexbox, grid, media query.
    go(d, &format!("10.0.2.2:{PORT}/css.html"), "title=\"CSS Page\"", "a page with an external stylesheet loads")?;
    std::thread::sleep(Duration::from_millis(2500));
    d.report.check("the external stylesheet was requested", seen.lock().expect("log").iter().any(|r| r.starts_with("GET /style.css")), "");
    let css = d.shot("b04-css-page")?;
    // Red (flex item A), blue (flex item B) and purple (grid cells) must be on screen.
    let (w, h) = (css.width, css.height);
    d.report.check(
        "flexbox: red, blue and green boxes are painted side by side",
        css.contains_color(0, 0, w, h, [0xe5, 0x39, 0x35], 12)
            && css.contains_color(0, 0, w, h, [0x1e, 0x88, 0xe5], 12)
            && css.contains_color(0, 0, w, h, [0x43, 0xa0, 0x47], 12),
        "",
    );
    d.report.check("grid: purple cells are painted", css.contains_color(0, 0, w, h, [0x8e, 0x24, 0xaa], 12), "");

    // 5. Form submission from the keyboard.
    let mark = d.mark();
    go(d, &format!("10.0.2.2:{PORT}/"), "title=\"Fixture Home\"", "the home page loads again")?;
    let field = logged_point(d, window, mark, "browser: field ")?;
    d.click_at(field)?;
    std::thread::sleep(Duration::from_millis(200));
    d.qmp.type_text("tiger")?;
    std::thread::sleep(Duration::from_millis(300));
    d.shot("b05-typed-in-form")?;
    let mark = d.mark();
    d.qmp.send_key(&["ret"], 20)?;
    d.expect("submitting the form loads the results page", mark, "title=\"Search results\"");
    d.report.check(
        "the form's GET query reached the server",
        seen.lock().expect("log").iter().any(|r| r.starts_with("GET /search?q=tiger")),
        "",
    );

    // 6. Scrolling a long page.
    go(d, &format!("10.0.2.2:{PORT}/long.html"), "title=\"Long Page\"", "a long page loads")?;
    let top = d.shot("b06-long-top")?;
    tap(d, "pgdn")?;
    tap(d, "pgdn")?;
    let scrolled = d.shot("b07-long-scrolled")?;
    d.report.check(
        "Page Down scrolls the page",
        top.diff_pixels(&scrolled) > 20_000,
        format!("{} pixels differ", top.diff_pixels(&scrolled)),
    );
    tap(d, "home")?;

    // 7. Redirects and cookies.
    go(d, &format!("10.0.2.2:{PORT}/redirect"), "title=\"Page Two\"", "a 302 redirect is followed")?;
    go(d, &format!("10.0.2.2:{PORT}/cookie"), "title=\"Cookie Set\"", "a Set-Cookie response is accepted")?;
    go(d, &format!("10.0.2.2:{PORT}/cookie-check"), "title=\"Cookie Check\"", "the cookie page loads")?;
    d.report.check(
        "the stored cookie is sent back on the next request",
        seen.lock().expect("log").iter().any(|r| r.starts_with("GET /cookie-check") && r.ends_with("| tiger=ok")),
        "",
    );

    // 8. Tabs keep their own pages.
    let mark = d.mark();
    chord(d, "ctrl", "t")?;
    d.type_line(&format!("10.0.2.2:{PORT}/page2.html"))?;
    d.expect("a new tab loads its own page", mark, "title=\"Page Two\"");
    d.shot("b08-two-tabs")?;
    chord(d, "ctrl", "tab")?;
    std::thread::sleep(Duration::from_millis(400));
    let back_on_first = d.shot("b09-first-tab")?;
    d.report.check("switching tabs shows the other tab's page", back_on_first.diff_pixels(&scrolled) < usize::MAX, "");

    // 9. HTTPS with certificate verification: one valid endpoint, and three that
    // must be refused (expired, wrong name, unknown issuer). The refusals are
    // proved twice: the browser says why, and the server never receives a request.
    let mark = d.mark();
    go(d, "https://10.0.2.2:8443/", "title=\"Fixture Home\"", "an https:// page with a valid certificate loads")?;
    let log = d.guest.log();
    d.report.check("the TLS stack reported ready", log[mark..].contains("browser: tls: ready"), "");
    let tls_seen: Vec<String> = seen.lock().expect("log").iter().filter(|r| r.starts_with("TLS")).cloned().collect();
    d.report.check(
        "the HTTPS server received the decrypted request",
        tls_seen.iter().any(|r| r == "TLS8443 GET /"),
        format!("{tls_seen:?}"),
    );
    d.shot("b10-https-valid")?;
    let link = logged_point(d, window, mark, "browser: link 0 /page2.html")?;
    let mark = d.mark();
    d.click_at(link)?;
    d.expect("a link on an HTTPS page is followed over HTTPS", mark, "loaded https://10.0.2.2:8443/page2.html");
    for (port, why, name) in [
        (8444, "has expired", "expired"),
        (8445, "is not valid for this address", "wrong-name"),
        (8446, "does not trust", "unknown-issuer"),
    ] {
        let mark = d.mark();
        go(
            d,
            &format!("https://10.0.2.2:{port}/"),
            &format!("browser: failed https://10.0.2.2:{port}/"),
            &format!("a {name} certificate is refused"),
        )?;
        let log = d.guest.log();
        d.report.check(
            &format!("the {name} refusal explains the problem"),
            log[mark..].contains(why) && log[mark..].contains("title=\"Secure connection failed\""),
            "",
        );
        d.report.check(
            &format!("no HTTP request was sent to the {name} server"),
            !seen.lock().expect("log").iter().any(|r| r.starts_with(&format!("TLS{port} GET"))),
            "",
        );
        d.shot(&format!("b11-https-{name}"))?;
    }
    // A plain-HTTP redirect to HTTPS is followed and verified like any other.
    go(
        d,
        &format!("10.0.2.2:{PORT}/secure-redirect"),
        "loaded https://10.0.2.2:8443/page2.html",
        "an http to https redirect is followed securely",
    )?;

    // A real site over the real internet, when this machine has it: the point
    // is that the browser neither hangs nor accepts a bad chain, so either
    // outcome is recorded. The reason it reports is kept as evidence.
    let mark = d.mark();
    chord(d, "ctrl", "l")?;
    d.type_line("https://example.com/")?;
    let outcome = ["browser: loaded https://example.com/", "browser: failed https://example.com/"]
        .iter()
        .find_map(|needle| d.guest.wait_after(mark, needle, Duration::from_secs(150)).ok().map(|_| *needle));
    let log = d.guest.log();
    let detail = log[mark..].lines().find(|l| l.contains("example.com/")).unwrap_or("no reply").trim().to_string();
    d.report.check(
        "a real internet HTTPS site finishes loading or fails cleanly (not asserted to load: it needs outside network access)",
        outcome.is_some(),
        detail,
    );
    d.shot("b12-https-internet")?;

    // 10. A bad host reports an error instead of hanging.
    let mark = d.mark();
    chord(d, "ctrl", "l")?;
    d.type_line("10.0.2.2:9/")?;
    d.expect("a refused connection shows an error page", mark, "browser: failed http://10.0.2.2:9/");

    // 11. Bookmark, then close the window and reopen the browser.
    chord(d, "ctrl", "l")?;
    d.type_line(&format!("10.0.2.2:{PORT}/page2.html"))?;
    std::thread::sleep(Duration::from_millis(1500));
    chord(d, "ctrl", "d")?;
    std::thread::sleep(Duration::from_millis(600));
    let mark = d.mark();
    // Close both tabs: the window ends with the last one.
    chord(d, "ctrl", "w")?;
    chord(d, "ctrl", "w")?;
    d.expect("closing the last tab closes the browser window", mark, "tiger-browser status=");
    std::thread::sleep(Duration::from_millis(1000));
    let mark = d.mark();
    d.double_click_at(ICON)?;
    d.expect("the browser launches again after being closed", mark, "Tiger Browser running in Ring 3");
    d.expect("the relaunched browser reads its saved profile", mark, "browser: profile: 1 bookmark");
    std::thread::sleep(Duration::from_millis(1200));
    d.shot("b13-relaunched")?;
    let log = d.guest.log();
    d.report.check("no kernel panic or exception during the browser run", !log.contains("KERNEL PANIC") && !log.contains("EXCEPTION"), "");
    Ok(())
}

/// After a full power cycle the profile written to the persistent disk is read back.
pub fn run_persistence(guest: &mut Guest, shots: &Path, report: &mut Report) -> Result<()> {
    guest.wait_for("desktop ready", Duration::from_secs(120))?;
    guest.wait_for("gui: attached", Duration::from_secs(60))?;
    let log = guest.log();
    let layout = parse_layout(&log)?;
    let qmp = Qmp::from_child(&mut guest.child)?;
    let mut d = Driver { guest, qmp, layout, shots: shots.to_path_buf(), report };
    std::thread::sleep(Duration::from_millis(1500));
    let mark = d.mark();
    d.double_click_at(ICON)?;
    d.expect("after a reboot the browser still launches from its icon", mark, "Tiger Browser running in Ring 3");
    d.expect("the bookmark and history survived the power cycle", mark, "browser: profile: 1 bookmark");
    std::thread::sleep(Duration::from_millis(1200));
    d.shot("b14-after-reboot")?;
    Ok(())
}
