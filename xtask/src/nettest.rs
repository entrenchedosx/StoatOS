//! `cargo xtask nettest`: boot TigerOS with virtio-net on QEMU user networking,
//! run the guest's native `nettest`, and verify its ICMP, DNS and HTTP results.
//!
//! The HTTP document is served by this process on the host loopback. QEMU's
//! user network maps the guest's gateway (10.0.2.2) to the host, so the guest
//! reaches this server through its own virtio-net driver and TCP stack. No
//! request is made on the guest's behalf: every PASS line below is printed by
//! the guest.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::qemu;
use crate::util::{self, Result, err};

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
    pub data_mib: u32,
}

fn evidence_dir() -> PathBuf {
    util::build_dir().join("nettest")
}

fn read_log(serial: &PathBuf) -> String {
    std::fs::read(serial).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

fn serve_http(stop: Arc<AtomicBool>, hits: Arc<AtomicUsize>) -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:8080").map_err(|e| format!("cannot bind host HTTP server on 127.0.0.1:8080: {e}"))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    hits.fetch_add(1, Ordering::Relaxed);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut request = [0u8; 2048];
                    let _ = stream.read(&mut request);
                    let body = b"TigerOS network test\n";
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                    let _ = stream.flush();
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => break,
            }
        }
    });
    Ok(port)
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    let toolchain = crate::cbuild::Toolchain::find()?;
    let libc = crate::cbuild::build_libc(&toolchain)?;
    // This image boots exactly the guest-side nettest; packing every C and C++
    // test executable would exceed the 128 MiB initramfs budget.
    let programs = crate::cbuild::build_named(&toolchain, &libc, &["nettest"])?;
    let image = crate::build_image_with_apps(opts.release, &[], None, &programs, &["c-nettest".to_string()], Some("tigeros-nettest.img"))?;
    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, opts.data_mib)?;
    let serial = evidence.join("serial.log");
    let _ = std::fs::remove_file(&serial);

    let stop = Arc::new(AtomicBool::new(false));
    let hits = Arc::new(AtomicUsize::new(0));
    let port = serve_http(stop.clone(), hits.clone())?;
    println!("host HTTP server: 127.0.0.1:{port} (guest reaches it as 10.0.2.2:{port})");

    let config = qemu::Config {
        network: true,
        image: image.clone(),
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer: false,
    };
    let mut child = qemu::command(&config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let started = Instant::now();
    let mut boot_error = None;
    loop {
        let log = read_log(&serial);
        if log.contains("nettest: DONE") {
            break;
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            boot_error = Some("the kernel failed before nettest completed".to_string());
            break;
        }
        if let Some(status) = child.try_wait()? {
            boot_error = Some(format!("QEMU exited ({status}) before nettest completed"));
            break;
        }
        if started.elapsed() > Duration::from_secs(300) {
            boot_error = Some("timed out waiting for nettest: DONE".to_string());
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    std::thread::sleep(Duration::from_millis(300));
    let log = read_log(&serial);
    qmp.quit();
    let _ = child.wait();
    stop.store(true, Ordering::Relaxed);

    let mut checks = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        checks.push((name.to_string(), ok, detail));
    };
    check("boot completed", boot_error.is_none(), boot_error.unwrap_or_default());
    check("guest ICMP", log.contains("nettest: PASS icmp"), String::new());
    check(
        "guest RECVFROM2 rejects a read-only source record without consuming the datagram",
        log.contains("nettest: PASS recvfrom2-record-fault"),
        String::new(),
    );
    // The public-name lookup depends on the host's resolver, which this test does not control, so a
    // timeout there is reported as unavailable, not as a guest failure (any other DNS error still
    // fails). TIGEROS_REQUIRE_EXTERNAL_DNS=1 makes the timeout fail too. The guest resolver's own
    // behaviour is tested deterministically by `cargo xtask dnstest`.
    let dns_ok = log.contains("nettest: PASS dns");
    let dns_unavailable = log.contains("nettest: EXTERNAL-UNAVAILABLE dns");
    let require_external = std::env::var("TIGEROS_REQUIRE_EXTERNAL_DNS").is_ok_and(|v| v == "1");
    check(
        "guest DNS through the host resolver (external, optional)",
        dns_ok || (dns_unavailable && !require_external),
        if dns_ok {
            String::new()
        } else if dns_unavailable {
            String::from("UNAVAILABLE: the host resolver gave no answer within the guest's retry schedule (not a guest failure)")
        } else {
            String::from("the guest reported a DNS failure other than a timeout")
        },
    );
    check("guest HTTP", log.contains("nettest: PASS http"), String::new());
    check("guest summary has no failures", log.contains("nettest: SUMMARY fail=0"), String::new());
    check("no kernel exception or panic", !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC"), String::new());
    check(
        "host HTTP server received the guest request",
        hits.load(Ordering::Relaxed) > 0,
        format!("requests={}", hits.load(Ordering::Relaxed)),
    );

    for line in log.lines().filter(|line| line.contains("net:") || line.contains("nettest:") || line.contains("virtio-net")) {
        println!("  guest: {line}");
    }
    let failures = checks.iter().filter(|(_, ok, _)| !ok).count();
    let verdict = format!(
        "TigerOS network test: {}\nchecks={} failures={}\nrequest_hits={}\nserial={}\n",
        if failures == 0 { "PASS" } else { "FAIL" },
        checks.len(),
        failures,
        hits.load(Ordering::Relaxed),
        serial.display()
    );
    std::fs::write(evidence.join("result.txt"), &verdict)?;
    println!("{verdict}");
    for (name, ok, detail) in &checks {
        println!("  [{}] {name} {detail}", if *ok { "ok" } else { "FAIL" });
    }
    if failures > 0 {
        return err(format!("{failures} network check(s) failed; evidence in {}", evidence.display()));
    }
    Ok(())
}
