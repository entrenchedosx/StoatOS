#![no_std]
#![no_main]

use core::arch::global_asm;
use core::sync::atomic::{AtomicU32, Ordering};
use tiger_rt::{
    self as rt,
    sync::{Condvar, Mutex},
    thread,
};

rt::entry!(main);

const THREADS: usize = 4;
const PATH: &str = "/home/tiger/platform-demo.txt";
const BODY: &[u8] = b"TigerOS 0.4 native multithreaded filesystem roundtrip\n";

global_asm!(
    ".section .tdata,\"awT\",@progbits",
    ".balign 64",
    ".local __tiger_tls_counter",
    "__tiger_tls_counter:",
    "    .quad 0",
    ".text",
    ".balign 16",
    ".globl tiger_tls_get",
    ".hidden tiger_tls_get",
    ".type tiger_tls_get,@function",
    "tiger_tls_get:",
    "    movq %fs:__tiger_tls_counter@tpoff, %rax",
    "    ret",
    ".globl tiger_tls_set",
    ".hidden tiger_tls_set",
    ".type tiger_tls_set,@function",
    "tiger_tls_set:",
    "    movq %rdi, %fs:__tiger_tls_counter@tpoff",
    "    ret",
    options(att_syntax),
);

unsafe extern "C" {
    fn tiger_tls_get() -> u64;
    fn tiger_tls_set(value: u64);
}

fn tls_get() -> u64 {
    // SAFETY: the kernel initializes this thread's FS base from the PT_TLS
    // template before the thread can execute; the accessor is a plain load.
    unsafe { tiger_tls_get() }
}

fn tls_set(value: u64) {
    // SAFETY: writes only this thread's private TLS word.
    unsafe { tiger_tls_set(value) }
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
