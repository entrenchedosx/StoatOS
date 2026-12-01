#![no_std]
#![no_main]

extern crate alloc;

use alloc::{format, vec, vec::Vec};
use core::arch::global_asm;
use core::sync::atomic::{AtomicU32, Ordering};
use stoat_rt::{
    self as rt,
    sync::{Condvar, Mutex},
    thread,
};

rt::entry!(main);

const THREADS: usize = 4;
const PATH: &str = "/home/stoat/platform-demo.txt";
const BODY: &[u8] = b"StoatOS 0.4 native multithreaded filesystem roundtrip\n";

global_asm!(
    ".section .tdata,\"awT\",@progbits",
    ".balign 64",
    ".local __stoat_tls_counter",
    "__stoat_tls_counter:",
    "    .quad 0",
    ".text",
    ".balign 16",
    ".globl stoat_tls_get",
    ".hidden stoat_tls_get",
    ".type stoat_tls_get,@function",
    "stoat_tls_get:",
    "    movq %fs:__stoat_tls_counter@tpoff, %rax",
    "    ret",
    ".globl stoat_tls_set",
    ".hidden stoat_tls_set",
    ".type stoat_tls_set,@function",
    "stoat_tls_set:",
    "    movq %rdi, %fs:__stoat_tls_counter@tpoff",
    "    ret",
    options(att_syntax),
);

unsafe extern "C" {
    fn stoat_tls_get() -> u64;
    fn stoat_tls_set(value: u64);
}

fn tls_get() -> u64 {
    // SAFETY: the kernel initializes this thread's FS base from the PT_TLS
    // template before the thread can execute; the accessor is a plain load.
    unsafe { stoat_tls_get() }
}

fn tls_set(value: u64) {
    // SAFETY: writes only this thread's private TLS word.
    unsafe { stoat_tls_set(value) }
}

fn check(condition: bool, message: &str) {
    if !condition {
        rt::print("platform-demo FAILED: ");
        rt::print(message);
        rt::print("\n");
        rt::exit(1);
    }
}

struct Shared {
    completed: usize,
    sum: u64,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { completed: 0, sum: 0 });
static CONDITION: Condvar = Condvar::new();
static ATOMIC_SUM: AtomicU32 = AtomicU32::new(0);
static FUTEX_WORD: AtomicU32 = AtomicU32::new(7);
static LOCK_CHAIN: Mutex<usize> = Mutex::new(0);
static LOCK_READY: AtomicU32 = AtomicU32::new(0);
static LOCK_DONE: AtomicU32 = AtomicU32::new(0);

extern "C" fn contended_worker(_: usize) -> ! {
    LOCK_READY.fetch_add(1, Ordering::SeqCst);
    let mut value = LOCK_CHAIN.lock();
    *value += 1;
    // Holding the lock over a sleep makes all remaining workers contend even
    // if a test host happens to schedule them unusually late.
    let _ = rt::sleep(2);
    drop(value);
    LOCK_DONE.fetch_add(1, Ordering::SeqCst);
    thread::exit(0)
}

fn mutex_wake_chain() {
    let guard = LOCK_CHAIN.lock();
    let mut tids = [0; THREADS];
    for tid in &mut tids {
        *tid = thread::spawn(contended_worker, 0).unwrap_or_else(|_| rt::exit(2));
    }
    let deadline = rt::time_ms() + 5000;
    while LOCK_READY.load(Ordering::SeqCst) < THREADS as u32 && rt::time_ms() < deadline {
        let _ = rt::sleep(1);
    }
    check(LOCK_READY.load(Ordering::SeqCst) == THREADS as u32, "mutex waiters started");
    let _ = rt::sleep(20);
    drop(guard);
    while LOCK_DONE.load(Ordering::SeqCst) < THREADS as u32 && rt::time_ms() < deadline {
        let _ = rt::sleep(1);
    }
    check(LOCK_DONE.load(Ordering::SeqCst) == THREADS as u32, "mutex wake chain stranded a waiter");
    for tid in tids {
        check(thread::join(tid) == Ok(0), "contended mutex worker join");
    }
    check(*LOCK_CHAIN.lock() == THREADS, "contended mutex aggregate");
    rt::print("platform-demo mutex-wake-chain PASS waiters=4\n");
}

fn runtime_memory() {
    let mut blocks = Vec::with_capacity(128);
    let before = rt::memory_info().unwrap_or_else(|_| rt::exit(2));
    for value in 0..128u8 {
        blocks.push(vec![value; 32 * 1024]);
    }
    for (index, block) in blocks.iter().enumerate() {
        check(block.iter().all(|&byte| byte == index as u8), "arena allocation contents");
    }
    let during = rt::memory_info().unwrap_or_else(|_| rt::exit(2));
    check(during.heap_bytes >= before.heap_bytes + 2 * 1024 * 1024, "arena growth not observed");
    blocks.clear();
    let after = rt::memory_info().unwrap_or_else(|_| rt::exit(2));
    check(after.heap_bytes <= before.heap_bytes + 1024 * 1024, "empty arenas were retained");
    check(after.heap_bytes < during.heap_bytes, "arena pages not returned");
    for value in 0..128u8 {
        blocks.push(vec![value; 32 * 1024]);
    }
    check(blocks.iter().enumerate().all(|(index, block)| block[0] == index as u8 && block[block.len() - 1] == index as u8), "arena reuse");
    drop(blocks);
    let initial = rt::memory_info().unwrap_or_else(|_| rt::exit(2));
    let mut large = rt::Pages::allocate(1024).unwrap_or_else(|_| rt::exit(2));
    check(large.as_slice().iter().all(|&byte| byte == 0), "large allocation zeroing");
    large.as_mut_slice()[0] = 0x5a;
    large.as_mut_slice()[4 * 1024 * 1024 - 1] = 0xa5;
    check(rt::memory_info().unwrap_or_default().heap_bytes == initial.heap_bytes + 4 * 1024 * 1024, "large allocation accounting");
    let released_address = large.as_slice().as_ptr() as usize;
    drop(large);
    check(rt::memory_info().unwrap_or_default().heap_bytes == initial.heap_bytes, "large allocation reclaimed");
    // SAFETY: hostile scalar/pointer probes intentionally ask the kernel to
    // reject unmapped, read-only and malformed output buffers without writing.
    unsafe {
        check(rt::syscall(rt::number::MEMORY_INFO, 0, 32, 0, 0) == -14, "memory info null output");
        check(rt::syscall(rt::number::MEMORY_INFO, main as *const () as usize, 32, 0, 0) == -14, "memory info RX output");
        check(rt::syscall(rt::number::MEMORY_INFO, released_address, 32, 0, 0) == -14, "memory info freed output");
        check(rt::syscall(rt::number::MEMORY_INFO, 0, 31, 0, 0) == -22, "memory info length");
        check(rt::syscall(rt::number::MEMORY_INFO, 0, 32, 1, 0) == -22, "memory info reserved argument");
    }
    rt::print(&format!(
        "platform-demo memory PASS arenas before={} peak={} after={} large=4194304 reclaimed\n",
        before.heap_bytes, during.heap_bytes, after.heap_bytes
    ));
}

fn high_resolution_clock() {
    // Use the raw ABI as well as the wrapper: a fallback on an older kernel
    // must not turn a missing syscall into a false integration-test pass.
    // SAFETY: MONOTONIC_US takes scalar arguments only.
    let start = unsafe { rt::syscall(rt::number::MONOTONIC_US, 0, 0, 0, 0) };
    check(start >= 0, "microsecond clock syscall");
    let mut previous = start as u64;
    let mut minimum_delta = u64::MAX;
    for _ in 0..1024 {
        let now = rt::time_us();
        check(now >= previous, "microsecond clock reversed");
        if now > previous {
            minimum_delta = minimum_delta.min(now - previous);
        }
        previous = now;
    }
    check(previous > start as u64, "microsecond clock did not advance");
    rt::print(&format!(
        "platform-demo clock PASS samples=1024 elapsed_us={} minimum_delta_us={}\n",
        previous - start as u64,
        minimum_delta
    ));
}

extern "C" fn worker(arg: usize) -> ! {
    let value = 0x1000u64 + arg as u64;
    tls_set(value);
    ATOMIC_SUM.fetch_add(arg as u32 + 1, Ordering::SeqCst);
    // Let other threads run while this thread's TLS is live.
    let _ = rt::sleep(5 + arg);
    check(tls_get() == value, "TLS changed across preemption");

    let mut shared = SHARED.lock();
    shared.completed += 1;
    shared.sum += value;
    CONDITION.notify_all();
    drop(shared);
    check(tls_get() == value, "TLS changed after condvar wake");
    thread::exit(0)
}

fn filesystem_roundtrip() {
    check(rt::write_file(PATH, BODY).is_ok(), "write file");
    let mut output = [0u8; 128];
    let read = rt::read_file(PATH, &mut output).unwrap_or(0);
    check(read == BODY.len(), "read length");
    check(&output[..read] == BODY, "read contents");
    check(rt::remove(PATH).is_ok(), "remove file");
}

fn run_wave() {
    {
        let mut shared = SHARED.lock();
        shared.completed = 0;
        shared.sum = 0;
    }
    ATOMIC_SUM.store(0, Ordering::SeqCst);
    let mut tids = [0usize; THREADS];
    for (index, tid) in tids.iter_mut().enumerate() {
        *tid = thread::spawn(worker, index).unwrap_or_else(|_| {
            rt::print("platform-demo FAILED: thread create\n");
            rt::exit(2)
        });
        check(thread::current() != *tid, "unique thread identifiers");
    }
    let mut shared = SHARED.lock();
    while shared.completed < THREADS {
        CONDITION.wait(&mut shared);
    }
    let expected_sum: u64 = (0..THREADS).map(|i| 0x1000 + i as u64).sum();
    check(shared.sum == expected_sum, "mutex-protected aggregate");
    check(shared.completed == THREADS, "condvar completion count");
    drop(shared);
    check(ATOMIC_SUM.load(Ordering::SeqCst) == 10, "atomic total");
    for tid in tids {
        check(thread::join(tid) == Ok(0), "join thread status");
    }
}

fn main() -> ! {
    check(rt::version() == Ok(rt::ABI_VERSION), "ABI version");
    high_resolution_clock();
    runtime_memory();
    mutex_wake_chain();
    tls_set(0xAAAA_0000);
    check(matches!(rt::futex::wait(&FUTEX_WORD, 7, 2), Err(error) if error.0 == rt::futex::TIMED_OUT), "timed futex wake");
    // A second wave must reuse the thread slots whose stacks and TLS mappings
    // the first wave's joins released.
    run_wave();
    run_wave();
    check(tls_get() == 0xAAAA_0000, "main-thread TLS isolation");
    filesystem_roundtrip();
    rt::print("platform-demo PASS threads=8 tls=8 mutex condvar futex-timeout join-reuse fs\n");
    rt::exit(0)
}
