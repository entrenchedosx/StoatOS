//! `cargo xtask listentest`: boot StoatOS with a forwarded TCP port and drive
//! real inbound connections to a guest listener.
//!
//! QEMU user networking forwards host loopback port 8099 to the same guest
//! port. The host side of this test only opens ordinary TCP connections and
//! reads what the guest echoes; every accept, read and readiness decision
//! below is made by guest code running on the kernel's own stack.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::qemu;
use crate::util::{self, Result, err};

const PORT: u16 = 8099;

pub struct Options {
    pub release: bool,
    pub tcg: bool,
    pub memory_mib: u32,
}

fn evidence_dir() -> PathBuf {
    util::build_dir().join("listentest")
}

fn read_log(serial: &Path) -> String {
    std::fs::read(serial).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default()
}

fn wait_for(child: &mut std::process::Child, serial: &Path, needle: &str, timeout: Duration) -> Result<()> {
    let started = Instant::now();
    loop {
        let log = read_log(serial);
        if log.contains(needle) {
            return Ok(());
        }
        if log.contains("KERNEL EXCEPTION") || log.contains("KERNEL PANIC") {
            return err(format!("the kernel failed while waiting for {needle:?}"));
        }
        if let Some(status) = child.try_wait()? {
            return err(format!("QEMU exited ({status}) before {needle:?} appeared"));
        }
        if started.elapsed() > timeout {
            return err(format!("timed out after {:.0} s waiting for {needle:?}", started.elapsed().as_secs_f64()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn connect() -> Result<TcpStream> {
    let stream =
        TcpStream::connect(("127.0.0.1", PORT)).map_err(|e| format!("cannot connect to the guest listener on 127.0.0.1:{PORT}: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(20)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

/// Reads one newline-terminated echo. `Ok(None)` means the peer closed or the
/// read timed out, which is the expected outcome for a connection the guest
/// dropped because its accept queue was full.
fn read_line(stream: &mut TcpStream) -> Option<String> {
    stream.set_read_timeout(Some(Duration::from_secs(8))).ok()?;
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while line.len() < 4096 {
        match stream.read(&mut byte) {
            Ok(0) => return None,
            Ok(_) => {
                line.push(byte[0]);
                if byte[0] == b'\n' {
                    return String::from_utf8(line).ok();
                }
            }
            Err(_) => return None,
        }
    }
    None
}

/// Opens a connection and writes its request without waiting for a reply. The
/// caller holds the stream so several connections are pending in the guest at
/// the same time; reading one at a time would let the guest drain the queue
/// between connects and hide the backlog's real depth.
fn open_request(payload: &str) -> Result<TcpStream> {
    let mut stream = connect()?;
    stream.write_all(payload.as_bytes()).map_err(|e| format!("cannot write to the guest listener: {e}"))?;
    Ok(stream)
}

pub fn run(opts: &Options) -> Result<()> {
    let _lock = util::ValidationLock::acquire()?;
    // Fail before booting if the host port cannot be forwarded.
    let probe = TcpListener::bind(("127.0.0.1", PORT)).map_err(|e| format!("host port {PORT} is already in use: {e}"))?;
    drop(probe);

    let toolchain = crate::cbuild::Toolchain::find()?;
    let libc = crate::cbuild::build_libc(&toolchain)?;
    let programs = crate::cbuild::build_named(&toolchain, &libc, &["listentest"])?;
    let image =
        crate::build_image_with_apps(opts.release, &[], None, &programs, &["c-listentest".to_string()], Some("stoatos-listentest.img"))?;

    let evidence = evidence_dir();
    std::fs::create_dir_all(&evidence)?;
    let data = evidence.join("data.img");
    let _ = std::fs::remove_file(&data);
    crate::image::ensure_data_image_mib(&data, 128)?;
    let serial = evidence.join("serial.log");
    let _ = std::fs::remove_file(&serial);

    let config = qemu::Config {
        network: true,
        image,
        data_image: data,
        memory_mib: opts.memory_mib,
        headless: true,
        accel: if opts.tcg { qemu::Accel::Tcg } else { qemu::Accel::Auto },
        serial: qemu::Serial::File(serial.clone()),
        qmp_stdio: true,
        absolute_pointer: false,
    };
    println!("booting StoatOS; host 127.0.0.1:{PORT} forwards to the guest's listener");
    let mut child = qemu::command_with_forward(&config, PORT)?.spawn().map_err(|e| format!("cannot start QEMU: {e}"))?;
    let mut qmp = qemu::Qmp::from_child(&mut child)?;

    let mut host_checks: Vec<(String, bool, String)> = Vec::new();
    let mut run = || -> Result<()> {
        // One blocking accept.
        wait_for(&mut child, &serial, "listentest: CONNECT-ONE", Duration::from_secs(180))?;
        let mut stream = open_request("hello-one\n")?;
        let single = read_line(&mut stream);
        host_checks.push(("host single connection echoed".into(), single.as_deref() == Some("echo:hello-one\n"), format!("{single:?}")));

        // Four connections pending at once.
        wait_for(&mut child, &serial, "listentest: BATCH-READY", Duration::from_secs(60))?;
        let mut streams = Vec::new();
        for index in 0..4 {
            streams.push(open_request(&format!("batch-{index}\n"))?);
        }
        let echoes: Vec<Option<String>> = streams.iter_mut().map(read_line).collect();
        let mut payloads: Vec<String> = echoes.into_iter().flatten().collect();
        payloads.sort();
        let expected: Vec<String> = (0..4).map(|index| format!("echo:batch-{index}\n")).collect();
        host_checks.push(("host four pending connections echoed".into(), payloads == expected, format!("{payloads:?}")));

        // Five connections against a queue that holds four.
        wait_for(&mut child, &serial, "listentest: OVERFLOW-READY", Duration::from_secs(60))?;
        let mut streams = Vec::new();
        for index in 0..5 {
            streams.push(open_request(&format!("over-{index}\n"))?);
        }
        let mut accepted = 0;
        for stream in streams.iter_mut() {
            if read_line(stream).is_some() {
                accepted += 1;
            }
        }
        host_checks.push((
            "backlog overflow echoed exactly four connections".into(),
            accepted == 4,
            format!("accepted={accepted} dropped={}", 5 - accepted),
        ));

        wait_for(&mut child, &serial, "listentest: FINAL-READY", Duration::from_secs(60))?;
        let mut stream = open_request("final\n")?;
        let last = read_line(&mut stream);
        host_checks.push(("host post-overflow connection echoed".into(), last.as_deref() == Some("echo:final\n"), format!("{last:?}")));
        wait_for(&mut child, &serial, "listentest: DONE", Duration::from_secs(60))?;
        Ok(())
    };
    let outcome = run();
    std::thread::sleep(Duration::from_millis(250));
    let log = read_log(&serial);
    qmp.quit();
    let _ = child.wait();

    if let Err(error) = outcome {
        std::fs::write(evidence.join("serial.log"), &log)?;
        return err(format!("{error}; serial log: {}", serial.display()));
    }

    let mut checks: Vec<(String, bool, String)> = host_checks;
    let guest_pass = |name: &str| log.contains(&format!("listentest: PASS {name}"));
    for name in [
        "interface-connected",
        "listener-created",
        "idle-listener-not-readable",
        "nonblocking-accept-would-block",
        "blocking-accept",
        "multiple-pending-connections",
        "backlog-overflow-drops-excess",
        "listener-accepts-after-overflow",
    ] {
        checks.push((format!("guest {name}"), guest_pass(name), String::new()));
    }
    checks.push(("guest summary has no failures".into(), log.contains("listentest: SUMMARY fail=0"), String::new()));
    checks.push(("no kernel exception or panic".into(), !log.contains("KERNEL EXCEPTION") && !log.contains("KERNEL PANIC"), String::new()));

    for line in log.lines().filter(|line| line.contains("listentest:") || line.contains("net:")) {
        println!("  guest: {line}");
    }
    let failures = checks.iter().filter(|(_, ok, _)| !ok).count();
    let verdict = format!(
        "StoatOS listener/accept test: {}\nchecks={} failures={}\nserial={}\n",
        if failures == 0 { "PASS" } else { "FAIL" },
        checks.len(),
        failures,
        serial.display()
    );
    std::fs::write(evidence.join("result.txt"), &verdict)?;
    println!("{verdict}");
    for (name, ok, detail) in &checks {
        println!("  [{}] {name} {detail}", if *ok { "ok" } else { "FAIL" });
    }
    if failures > 0 {
        return err(format!("{failures} listener check(s) failed; evidence in {}", evidence.display()));
    }
    Ok(())
}
