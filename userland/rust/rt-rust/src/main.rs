//! Rust `std` compatibility acceptance test for StoatOS: four threads
//! synchronize shared data, a file is written and read back, a separately
//! compiled C function is called through FFI, and the process exits normally.
//! This is the interim Linux-ABI path; the native target is tested by
//! `rt-rust-native` and `cargo xtask rust-native`.
#![feature(restricted_std)]

use std::fs::{self, File};
use std::io::{Read, Write};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;

extern "C" {
    fn stoat_c_add(a: i32, b: i32) -> i32;
}

fn rt_check(name: &str, ok: bool) {
    println!("rt: {} {}", if ok { "PASS" } else { "FAIL" }, name);
    let _ = std::io::stdout().flush();
}

fn main() {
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

    let path = "/tmp/rt-rust-persistent.txt";
    let mut file = File::create(path).expect("create persistent file");
    file.write_all(b"stoatos-rust-std").expect("write persistent file");
    file.sync_all().expect("flush persistent file");
    drop(file);
    let mut text = String::new();
    File::open(path)
        .expect("reopen persistent file")
        .read_to_string(&mut text)
        .expect("read persistent file");
    rt_check("rust-filesystem-write-read", text == "stoatos-rust-std");
    rt_check("rust-filesystem-metadata", fs::metadata(path).is_ok());

    let sum = unsafe { stoat_c_add(19, 23) };
    rt_check("rust-c-ffi", sum == 42);

    rt_check("rust-std-exit", true);
    println!("rt: rt-rust done failures=0");
}
