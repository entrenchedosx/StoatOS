//! Deterministic local DNS test (`cargo xtask dnstest`).
//!
//! A UDP server on the host loopback plays the resolver. The guest is configured statically
//! (`/etc/network.conf`: its own address, gateway 10.0.2.2 and `dns=10.0.2.2` with the fixture's
//! port), so nothing here touches the host's real resolver or the internet. The guest program
//! `c-dnstest` resolves a fixed list of names; each name makes the fixture misbehave in one
//! scripted way, and the fixture counts the queries it saw per name. The checks compare both
//! sides: what the guest reported (address, errno, elapsed guest time) and what the fixture saw
//! (how many queries, whether each was a well-formed recursive A/IN question).
//!
//! The public-resolver check stays in `cargo xtask nettest`, where it is labelled external.
use std::collections::HashMap;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::qemu;
use crate::util::{self, Result, err};

#[derive(Clone, Debug)]
enum Script {
    Answer([u8; 4]),
    Rcode(u8),
    NoAnswers,
    Malformed,
    /// A reply carrying another query's id (and an address that must never be used), then the real one.
    WrongIdThenAnswer([u8; 4]),
    /// A reply with the right id but a different question, then the real one.
    WrongQuestionThenAnswer([u8; 4]),
    /// Answer every query after this many milliseconds.
    Delayed(u64, [u8; 4]),
    /// Ignore the first `n` queries, answer the next.
    DropFirst(usize, [u8; 4]),
    Silent,
}

fn script_for(name: &str) -> Script {
    match name {
        "ok.test" => Script::Answer([192, 0, 2, 10]),
        "nx.test" => Script::Rcode(3),
        "noanswer.test" => Script::NoAnswers,
        "servfail.test" => Script::Rcode(2),
        "refused.test" => Script::Rcode(5),
        "bad.test" => Script::Malformed,
        "wrongid.test" => Script::WrongIdThenAnswer([192, 0, 2, 12]),
        "wrongname.test" => Script::WrongQuestionThenAnswer([192, 0, 2, 17]),
        "slow.test" => Script::Delayed(700, [192, 0, 2, 13]),
        "late.test" => Script::Delayed(2100, [192, 0, 2, 14]),
        "lose1.test" => Script::DropFirst(1, [192, 0, 2, 15]),
        "lose2.test" => Script::DropFirst(2, [192, 0, 2, 16]),
        _ => Script::Silent,
    }
}

/// What the fixture observed about one name.
#[derive(Default, Clone, Debug)]
struct Seen {
    queries: usize,
    well_formed: bool,
}

/// Decodes the question of a query: `(id, name, qtype, qclass, flags)`.
fn parse_query(packet: &[u8]) -> Option<(u16, String, u16, u16, u16)> {
    if packet.len() < 17 {
        return None;
    }
    let id = u16::from_be_bytes([packet[0], packet[1]]);
    let flags = u16::from_be_bytes([packet[2], packet[3]]);
    let mut at = 12;
    let mut name = String::new();
    loop {
        let len = *packet.get(at)? as usize;
        at += 1;
        if len == 0 {
            break;
        }
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(std::str::from_utf8(packet.get(at..at + len)?).ok()?);
        at += len;
    }
    let qtype = u16::from_be_bytes([*packet.get(at)?, *packet.get(at + 1)?]);
    let qclass = u16::from_be_bytes([*packet.get(at + 2)?, *packet.get(at + 3)?]);
    Some((id, name, qtype, qclass, flags))
}

fn reply(query: &[u8], rcode: u8, answer: Option<[u8; 4]>, id: u16) -> Vec<u8> {
    // Header + the original question, then at most one A record using a name pointer.
    let question_end = 12 + query[12..].iter().position(|&b| b == 0).map_or(0, |p| p + 1) + 4;
    let mut out = Vec::new();
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&(0x8180u16 | u16::from(rcode)).to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&u16::from(answer.is_some()).to_be_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&query[12..question_end.min(query.len())]);
    if let Some(ip) = answer {
        out.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        out.extend_from_slice(&ip);
    }
    out
}

fn serve(socket: UdpSocket, stop: Arc<AtomicBool>, seen: Arc<Mutex<HashMap<String, Seen>>>) {
    let _ = socket.set_read_timeout(Some(Duration::from_millis(100)));
    let mut buffer = [0u8; 1500];
    while !stop.load(Ordering::Relaxed) {
        let Ok((length, from)) = socket.recv_from(&mut buffer) else { continue };
        let packet = buffer[..length].to_vec();
        let Some((id, name, qtype, qclass, flags)) = parse_query(&packet) else { continue };
        let count = {
            let mut seen = seen.lock().expect("fixture state");
            let entry = seen.entry(name.clone()).or_default();
            entry.queries += 1;
            entry.well_formed =
                (entry.queries == 1 || entry.well_formed) && qtype == 1 && qclass == 1 && flags & 0x8000 == 0 && flags & 0x0100 != 0;
            entry.queries
        };
        let send = |data: Vec<u8>, after_ms: u64| {
            let socket = socket.try_clone().expect("clone fixture socket");
            std::thread::spawn(move || {
                if after_ms > 0 {
                    std::thread::sleep(Duration::from_millis(after_ms));
                }
                let _ = socket.send_to(&data, from);
            });
        };
        match script_for(&name) {
            Script::Answer(ip) => send(reply(&packet, 0, Some(ip), id), 0),
            Script::Rcode(code) => send(reply(&packet, code, None, id), 0),
            Script::NoAnswers => send(reply(&packet, 0, None, id), 0),
            Script::Malformed => {
                // The right id, a response header that claims an answer, and nothing after it.
                let mut data = reply(&packet, 0, None, id);
                data.truncate(12);
                data[7] = 1;
                send(data, 0)
            }
            Script::WrongIdThenAnswer(ip) => {
                send(reply(&packet, 0, Some([192, 0, 2, 99]), id ^ 0x5555), 0);
                send(reply(&packet, 0, Some(ip), id), 40)
            }
            Script::WrongQuestionThenAnswer(ip) => {
                let mut forged = reply(&packet, 0, Some([192, 0, 2, 99]), id);
                // Same id, same answer pointer, one byte of the echoed question changed. A
                // resolver that matches only the id accepts the forged address.
                if forged.len() > 14 {
                    forged[14] ^= 1;
                }
                send(forged, 0);
                send(reply(&packet, 0, Some(ip), id), 40)
            }
            Script::Delayed(ms, ip) => send(reply(&packet, 0, Some(ip), id), ms),
            Script::DropFirst(drops, ip) => {
                if count > drops {
                    send(reply(&packet, 0, Some(ip), id), 0)
                }
            }
            Script::Silent => {}
        }
    }
}

/// One scripted name: expected address, expected errno, expected query count, guest time range in ms.
type Case<'a> = (&'a str, Option<&'a str>, Option<i64>, usize, (i64, i64));

struct Guest {
    address: Option<String>,
    errno: Option<i64>,
    millis: i64,
}

fn parse_guest(log: &str, name: &str, nth: usize) -> Option<Guest> {
    let needle = format!("dnstest: name={name} ");
    let line = log.lines().filter(|l| l.contains(&needle)).nth(nth)?;
    let field = |key: &str| line.split(&format!(" {key}=")).nth(1).and_then(|r| r.split_whitespace().next());
    Some(Guest {
        address: field("result").map(String::from),
        errno: field("errno").and_then(|v| v.parse().ok()),
        millis: field("ms").and_then(|v| v.parse().ok()).unwrap_or(-1),
    })
}

pub fn run(release: bool, tcg: bool, memory_mib: u32) -> Result<()> {
    // This fixture is larger than the product image on purpose: a virtio-net
    // NIC, the DNS program and a 16 MiB data disk. Below 512 MiB Limine's
    // high-memory allocator runs out before the kernel starts, which would look
    // like a DNS failure. The product's own 128 MiB boot is verified separately
    // by `cargo xtask bootlimit`; this guard must not be read as raising that
    // budget.
    if memory_mib < 512 {
        return err(format!(
            "dnstest needs at least 512 MiB (got {memory_mib}): its NIC and disk payload does not fit a 128 MiB \
             guest's bootloader allocation. Product 128 MiB boot: `cargo xtask bootlimit --tcg`"
        ));
    }
    let _lock = util::ValidationLock::acquire()?;
    let toolchain = crate::cbuild::Toolchain::find()?;
    let libc = crate::cbuild::build_libc(&toolchain)?;
    // Only this test's program belongs in the image. Building every user program made the
    // initramfs exceed the 128 MiB guest's payload budget before the resolver could run.
    let programs = crate::cbuild::build_named(&toolchain, &libc, &["dnstest"])?;

    let socket = UdpSocket::bind("127.0.0.1:0").map_err(|e| format!("cannot bind the DNS fixture: {e}"))?;
    let port = socket.local_addr()?.port();
    let seen: Arc<Mutex<HashMap<String, Seen>>> = Arc::default();
    let stop = Arc::new(AtomicBool::new(false));
    let server = {
        let (stop, seen) = (stop.clone(), seen.clone());
        std::thread::spawn(move || serve(socket, stop, seen))
    };
    println!("DNS fixture: 127.0.0.1:{port} (the guest reaches it as 10.0.2.2:{port})");

    let config = format!("ip=10.0.2.15/24\ngateway=10.0.2.2\ndns=10.0.2.2\ndns_port={port}\n");
    let image = crate::build_image_with_resources(
        release,
        &[],
        None,
        &programs,
        &["c-dnstest".to_string()],
        Some("tigeros-dnstest.img"),
        &[(String::from("/etc/network.conf"), config.into_bytes())],
    )?;
    let evidence = util::build_dir().join("validation").join("dnstest");
    let _ = std::fs::remove_dir_all(&evidence);
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    crate::image::ensure_data_image_mib(&data, 16)?;
    let serial = evidence.join("serial.log");
    let qemu_config = qemu::Config {
        network: true,
        image,
        data_image: data.clone(),
        memory_mib,
        headless: true,
        accel: if tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer: false,
    };
    let mut child = qemu::command(&qemu_config)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;
    let started = Instant::now();
    let read = |p: &std::path::Path| std::fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let mut boot_error = None;
    loop {
        let log = read(&serial);
        if log.contains("dnstest: DONE") {
            break;
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            boot_error = Some("the kernel failed before dnstest completed");
            break;
        }
        if child.try_wait()?.is_some() {
            boot_error = Some("QEMU exited before dnstest completed");
            break;
        }
        if started.elapsed() > Duration::from_secs(240) {
            boot_error = Some("timed out waiting for dnstest: DONE");
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    std::thread::sleep(Duration::from_millis(300));
    let log = read(&serial);
    qmp.quit();
    let _ = child.wait();
    stop.store(true, Ordering::Relaxed);
    let _ = server.join();
    let _ = std::fs::remove_file(&data);

    let seen = seen.lock().expect("fixture state").clone();
    let mut checks: Vec<(String, bool, String)> = Vec::new();
    checks.push(("guest ran the DNS program to the end".into(), boot_error.is_none(), boot_error.unwrap_or_default().into()));
    // (name, expected address, expected errno, expected queries, guest time range in ms)
    let cases: [Case; 12] = [
        ("ok.test", Some("192.0.2.10"), None, 1, (0, 1400)),
        ("nx.test", None, Some(2), 1, (0, 1400)),
        ("noanswer.test", None, Some(2), 1, (0, 1400)),
        ("servfail.test", None, Some(5), 1, (0, 1400)),
        ("refused.test", None, Some(111), 1, (0, 1400)),
        ("bad.test", None, Some(5), 1, (0, 1400)),
        ("wrongid.test", Some("192.0.2.12"), None, 1, (0, 1400)),
        ("wrongname.test", Some("192.0.2.17"), None, 1, (0, 1400)),
        ("slow.test", Some("192.0.2.13"), None, 1, (600, 1450)),
        ("late.test", Some("192.0.2.14"), None, 2, (1900, 3300)),
        ("lose1.test", Some("192.0.2.15"), None, 2, (1450, 3000)),
        ("lose2.test", Some("192.0.2.16"), None, 3, (2950, 4400)),
    ];
    for (name, address, errno, queries, (min_ms, max_ms)) in cases {
        let what = parse_guest(&log, name, 0);
        let fixture = seen.get(name).cloned().unwrap_or_default();
        let (ok, detail) = match &what {
            None => (false, String::from("the guest printed nothing for this name")),
            Some(g) => {
                let expected = g.address.as_deref() == address && g.errno == errno;
                let timed = (min_ms..=max_ms).contains(&g.millis);
                (
                    expected && timed,
                    format!("guest: address={:?} errno={:?} {} ms (expected {min_ms}..{max_ms})", g.address, g.errno, g.millis),
                )
            }
        };
        checks.push((format!("{name}: guest result"), ok, detail));
        checks.push((
            format!("{name}: fixture saw {queries} query(ies), each a recursive A/IN question"),
            fixture.queries == queries && fixture.well_formed,
            format!("saw {}, well-formed={}", fixture.queries, fixture.well_formed),
        ));
    }
    // A name nobody answers: three transmissions, then the guest's timeout error.
    let dead = parse_guest(&log, "dead.test", 0);
    let dead_seen = seen.get("dead.test").cloned().unwrap_or_default();
    checks.push((
        "dead.test: the guest gives up with ETIMEDOUT after its bounded schedule".into(),
        dead.as_ref().is_some_and(|g| g.errno == Some(110) && (4300..=5600).contains(&g.millis)),
        dead.map_or_else(|| "no line".into(), |g| format!("errno={:?} {} ms", g.errno, g.millis)),
    ));
    checks.push((
        "dead.test: the fixture saw exactly 3 transmissions of the same question".into(),
        dead_seen.queries == 3 && dead_seen.well_formed,
        format!("saw {}", dead_seen.queries),
    ));
    // The second lookup of ok.test is answered from the guest cache: no new query, no delay.
    let cached = parse_guest(&log, "ok.test", 1);
    checks.push((
        "ok.test again: served from the guest cache without a query".into(),
        cached.as_ref().is_some_and(|g| g.address.as_deref() == Some("192.0.2.10") && g.millis <= 50)
            && seen.get("ok.test").map(|s| s.queries) == Some(1),
        cached.map_or_else(|| "no line".into(), |g| format!("{:?} {} ms", g.address, g.millis)),
    ));
    checks.push(("no kernel exception or panic".into(), !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC"), String::new()));

    let failures = checks.iter().filter(|(_, ok, _)| !ok).count();
    for (name, ok, detail) in &checks {
        println!(
            "  [{}] {name}{}",
            if *ok { "PASS" } else { "FAIL" },
            if detail.is_empty() { String::new() } else { format!(" - {detail}") }
        );
    }
    std::fs::write(
        evidence.join("results.txt"),
        checks.iter().map(|(n, ok, d)| format!("{} {n} {d}\n", if *ok { "PASS" } else { "FAIL" })).collect::<String>(),
    )?;
    println!("\n{} checks, {failures} failed", checks.len());
    if failures > 0 {
        return err(format!("{failures} DNS check(s) failed; evidence in {}", evidence.display()));
    }
    Ok(())
}
