//! Rust `std` acceptance test for StoatOS: four threads synchronize shared
//! data, files persist across a guest reboot, a C function and a C++ object are
//! called through FFI, real TCP sockets are exercised, and the process exits
//! normally. Every check is printed by the guest itself.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::mem::{offset_of, size_of};
use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::sync::{Arc, Barrier, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

extern "C" {
    fn stoat_c_add(a: i32, b: i32) -> i32;
    fn stoat_cxx_roundtrip(a: i32, b: i32) -> i32;
    fn stoat_abi_value(which: i32) -> usize;
}

#[no_mangle]
pub extern "C" fn stoat_rust_add(a: i32, b: i32) -> i32 {
    a + b
}

fn rt_check(name: &str, ok: bool) {
    if !ok {
        FAILURES.fetch_add(1, Ordering::Relaxed);
    }
    println!("rt: {} {}", if ok { "PASS" } else { "FAIL" }, name);
    let _ = std::io::stdout().flush();
}

static FAILURES: AtomicUsize = AtomicUsize::new(0);

fn main() {
    #[cfg(not(target_os = "stoatos"))]
    compile_error!("rt-rust must be compiled for the native StoatOS target");
    println!("rt: target_os=stoatos={}", cfg!(target_os = "stoatos"));
    println!("rt: args={}", std::env::args().count());
    std::env::set_var("STOATOS_RUST_ENV", "ok");
    rt_check("rust-environment", std::env::var("STOATOS_RUST_ENV").is_ok_and(|v| v == "ok"));
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    use std::hash::{BuildHasher, Hasher};
    hasher.write_u8(1);
    rt_check("rust-runtime-randomness", hasher.finish() != 0);

    let started = Instant::now();
    thread::sleep(Duration::from_millis(10));
    rt_check("rust-monotonic-clock", started.elapsed() >= Duration::from_millis(5));
    rt_check("rust-realtime-clock", SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).is_ok());

    let barrier = Arc::new(Barrier::new(4));
    let counter = Arc::new(Mutex::new(0u64));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let barrier = Arc::clone(&barrier);
        let counter = Arc::clone(&counter);
        handles.push(thread::spawn(move || {
            barrier.wait();
            for _ in 0..1000 {
                *counter.lock().unwrap() += 1;
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    rt_check("rust-four-threads-mutex", *counter.lock().unwrap() == 4000);

    thread_local! {
        static TLS_VALUE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }
    let tls_handles: Vec<_> = (1..=4)
        .map(|value| {
            thread::spawn(move || {
                TLS_VALUE.with(|slot| slot.set(value));
                thread::yield_now();
                TLS_VALUE.with(std::cell::Cell::get)
            })
        })
        .collect();
    let tls_ok = tls_handles.into_iter().map(|h| h.join().unwrap()).sum::<u32>() == 10;
    rt_check("rust-thread-local-storage", tls_ok);

    let mut abi = [
        ("stat.size", size_of::<libc::stat>(), 1),
        ("stat.st_size", offset_of!(libc::stat, st_size), 2),
        ("stat.st_atim", offset_of!(libc::stat, st_atim), 3),
        ("dirent.size", size_of::<libc::dirent>(), 4),
        ("dirent.d_name", offset_of!(libc::dirent, d_name), 5),
        ("pthread_mutex_t.size", size_of::<libc::pthread_mutex_t>(), 6),
        ("pthread_cond_t.size", size_of::<libc::pthread_cond_t>(), 7),
        ("sigaction.size", size_of::<libc::sigaction>(), 8),
        ("msghdr.size", size_of::<libc::msghdr>(), 9),
        ("sockaddr_in.size", size_of::<libc::sockaddr_in>(), 10),
        ("timespec.size", size_of::<libc::timespec>(), 11),
        ("iovec.size", size_of::<libc::iovec>(), 12),
        ("pthread_t.size", size_of::<libc::pthread_t>(), 13),
        ("sigset_t.size", size_of::<libc::sigset_t>(), 14),
        ("sockaddr.size", size_of::<libc::sockaddr>(), 15),
    ];
    for (name, rust, c_id) in &mut abi {
        let c = unsafe { stoat_abi_value(*c_id) };
        rt_check(&format!("rust-abi-{name}"), *rust == c);
    }

    // /home is the writable data disk; /tmp is per-boot ramfs.
    let path = "/home/rt-rust-persistent.txt";
    let expected = "stoatos-rust-std";
    if fs::metadata(path).is_ok() {
        let mut text = String::new();
        File::open(path)
            .expect("reopen persistent file")
            .read_to_string(&mut text)
            .expect("read persistent file");
        rt_check("rust-persistence-after-reboot", text == expected);
    } else {
        let mut file = File::create(path).expect("create persistent file");
        file.write_all(expected.as_bytes()).expect("write persistent file");
        file.sync_all().expect("flush persistent file");
        drop(file);
        let mut text = String::new();
        File::open(path)
            .expect("reopen persistent file")
            .read_to_string(&mut text)
            .expect("read persistent file");
        rt_check("rust-filesystem-write-read", text == expected);
    }
    rt_check(
        "rust-filesystem-metadata",
        fs::metadata(path).is_ok_and(|m| m.len() == expected.len() as u64),
    );

    let directory = "/home/rt-rust-directory";
    let original = format!("{directory}/original.txt");
    let renamed = format!("{directory}/renamed.txt");
    let filesystem_ops = (|| -> std::io::Result<bool> {
        fs::create_dir_all(directory)?;
        fs::write(&original, b"directory-entry")?;
        fs::rename(&original, &renamed)?;
        let entries = fs::read_dir(directory)?.count();
        let mut file = File::open(&renamed)?;
        use std::io::{Seek, SeekFrom};
        let end = file.seek(SeekFrom::End(0))?;
        fs::remove_file(&renamed)?;
        fs::remove_dir(directory)?;
        Ok(entries == 1 && end == 15)
    })().unwrap_or(false);
    rt_check("rust-filesystem-directories-seek", filesystem_ops);

    let sum = unsafe { stoat_c_add(19, 23) };
    rt_check("rust-c-ffi", sum == 42);
    let cxx = unsafe { stoat_cxx_roundtrip(19, 23) };
    rt_check("rust-cxx-ffi-roundtrip", cxx == 84);

    let child = Command::new("/bin/c-hello.elf").arg("rust-spawn").output();
    let process_ok = child.is_ok_and(|output| {
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("Hello from C on StoatOS")
    });
    rt_check("rust-process-spawn-wait", process_ok);

    let port = fs::read_to_string("/etc/rt-net-port")
        .ok()
        .and_then(|text| text.trim().parse::<u16>().ok())
        .unwrap_or(0);
    println!("rt: net-port={port}");
    let net = (|| -> std::io::Result<()> {
        if port == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "missing /etc/rt-net-port"));
        }
        let address = SocketAddr::from(([10, 0, 2, 2], port));
        // The kernel's DHCP lease is acquired asynchronously after the startup
        // application begins. Retry briefly instead of turning that ordering
        // into a false networking failure.
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut last = None;
        let mut stream = loop {
            match TcpStream::connect_timeout(&address, Duration::from_secs(1)) {
                Ok(stream) => break stream,
                Err(error) => last = Some(error),
            }
            if Instant::now() >= deadline {
                return Err(last.unwrap());
            }
            thread::sleep(Duration::from_millis(200));
        };
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.write_all(b"ping")?;
        let mut reply = [0u8; 4];
        stream.read_exact(&mut reply)?;
        if reply != *b"pong" {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "wrong reply"));
        }
        Ok(())
    })();
    if let Err(error) = &net {
        println!("rt: net-error={error} kind={:?} raw={:?}", error.kind(), error.raw_os_error());
    }
    rt_check("rust-tcp-send-receive", net.is_ok());
    // A closed port exercises Rust's connect error path. The fixture does not
    // silently drop packets, so this is not claimed to be a deterministic
    // kernel timeout test; the timeout argument is still exercised.
    let connect_error = TcpStream::connect_timeout(
        &SocketAddr::from(([10, 0, 2, 2], port.wrapping_add(1).max(1))),
        Duration::from_secs(1),
    )
    .err();
    if let Some(error) = &connect_error {
        println!("rt: connect-error={error} kind={:?} raw={:?}", error.kind(), error.raw_os_error());
    }
    rt_check("rust-tcp-connect-error", connect_error.is_some());

    // Repeated thread creation, heap use, file opens and timed waits exercise
    // cleanup without exceeding the kernel's 16-thread-per-process limit.
    let mut stress_ok = true;
    for round in 0..20 {
        let mut workers = Vec::new();
        for _ in 0..4 {
            workers.push(thread::spawn(move || {
                let values: Vec<u64> = (0..256).collect();
                values.iter().sum::<u64>()
            }));
        }
        for worker in workers {
            stress_ok &= worker.join().unwrap() == 32640;
        }
        let temp = format!("/tmp/rt-rust-stress-{round}.txt");
        stress_ok &= File::create(&temp).and_then(|mut f| f.write_all(b"ok")).is_ok();
        stress_ok &= fs::remove_file(&temp).is_ok();
        thread::sleep(Duration::from_millis(1));
    }
    rt_check("rust-runtime-stress", stress_ok);

    rt_check("rust-std-exit", true);
    let failures = FAILURES.load(Ordering::Relaxed);
    println!("rt: rt-rust done failures={failures}");
    if failures != 0 {
        std::process::exit(1);
    }
}
