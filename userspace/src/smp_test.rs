//! Four genuinely concurrent Ring 3 threads.
//!
//! Each thread samples the logical CPU the kernel scheduled it on while doing
//! CPU-bound work. The program passes only when every thread completed and at
//! least two processors ran the workload; the four-vCPU gate additionally
//! requires at least three. Nothing here sleeps or yields inside the measured
//! loop, so a single-CPU kernel cannot manufacture the result by taking turns.

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const THREADS: usize = 4;

tiger_rt::entry!(main);

static START: AtomicU32 = AtomicU32::new(0);
static FINISHED: AtomicU32 = AtomicU32::new(0);
static CPU_MASK: AtomicU32 = AtomicU32::new(0);
static CPU_FIRST: [AtomicU32; THREADS] = [const { AtomicU32::new(u32::MAX) }; THREADS];
static CPU_LAST: [AtomicU32; THREADS] = [const { AtomicU32::new(u32::MAX) }; THREADS];
static CPU_SEEN: [AtomicU32; THREADS] = [const { AtomicU32::new(0) }; THREADS];
static ITERATIONS: [AtomicU64; THREADS] = [const { AtomicU64::new(0) }; THREADS];

fn record(index: usize, cpu: usize) {
    CPU_LAST[index].store(cpu as u32, Ordering::Relaxed);
    if cpu < 32 {
        CPU_SEEN[index].fetch_or(1u32 << cpu, Ordering::Relaxed);
    }
}

extern "C" fn worker(arg: usize) -> ! {
    let index = arg.min(THREADS - 1);
    let first = tiger_rt::cpu_index();
    CPU_FIRST[index].store(first as u32, Ordering::Relaxed);
    record(index, first);
    while START.load(Ordering::Acquire) == 0 {
        core::hint::spin_loop();
    }
    let deadline = tiger_rt::time_ms().saturating_add(500);
    let mut count = 0u64;
    while tiger_rt::time_ms() < deadline {
        for _ in 0..8192 {
            count = core::hint::black_box(count.wrapping_add(1));
        }
        // Sampling between batches records migration without turning the test
        // into a syscall benchmark.
        record(index, tiger_rt::cpu_index());
    }
    ITERATIONS[index].store(count, Ordering::Release);
    record(index, tiger_rt::cpu_index());
    FINISHED.fetch_add(1, Ordering::Release);
    tiger_rt::thread::exit(0)
}

/// One console write per line. The kernel logs each write separately, so a
/// report split across several calls cannot be read back as one record.
struct Line {
    bytes: [u8; 192],
    len: usize,
}

impl Line {
    fn new() -> Self {
        Self { bytes: [0; 192], len: 0 }
    }
    fn text(&mut self, text: &str) {
        let bytes = text.as_bytes();
        self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
    }
    fn number(&mut self, mut value: u64) {
        let mut digits = [0u8; 20];
        let mut count = 0;
        if value == 0 {
            self.bytes[self.len] = b'0';
            self.len += 1;
            return;
        }
        while value != 0 {
            digits[count] = b'0' + (value % 10) as u8;
            value /= 10;
            count += 1;
        }
        while count != 0 {
            count -= 1;
            self.bytes[self.len] = digits[count];
            self.len += 1;
        }
    }
    fn print(mut self) {
        self.bytes[self.len] = b'\n';
        self.len += 1;
        tiger_rt::print(core::str::from_utf8(&self.bytes[..self.len]).unwrap_or(""));
    }
}

fn main() -> ! {
    let mut tids = [0usize; THREADS];
    for (index, slot) in tids.iter_mut().enumerate() {
        match tiger_rt::thread::spawn(worker, index) {
            Ok(tid) => *slot = tid,
            Err(_) => {
                tiger_rt::print("smp-test: FAIL thread-create\n");
                tiger_rt::exit(1);
            }
        }
    }
    let main_cpu = tiger_rt::cpu_index();
    if main_cpu < 32 {
        CPU_MASK.fetch_or(1u32 << main_cpu, Ordering::Release);
    }
    START.store(1, Ordering::Release);
    // The workers run for 500 ms. Sleeping here lets the scheduler place them
    // on every online processor; the main thread rejoins afterwards.
    let _ = tiger_rt::sleep(750);
    for (index, tid) in tids.iter().enumerate() {
        match tiger_rt::thread::join(*tid) {
            Ok(status) => {
                let mut line = Line::new();
                line.text("smp-test: thread=");
                line.number(index as u64);
                line.text(" cpu_first=");
                line.number(CPU_FIRST[index].load(Ordering::Relaxed) as u64);
                line.text(" cpu_last=");
                line.number(CPU_LAST[index].load(Ordering::Relaxed) as u64);
                line.text(" cpus=");
                line.number(CPU_SEEN[index].load(Ordering::Relaxed) as u64);
                line.text(" iterations=");
                line.number(ITERATIONS[index].load(Ordering::Acquire));
                line.text(" status=");
                line.number(status as u64);
                line.print();
            }
            Err(_) => {
                tiger_rt::print("smp-test: FAIL thread-join\n");
                tiger_rt::exit(1);
            }
        }
    }
    let finished = FINISHED.load(Ordering::Acquire);
    let mut mask = CPU_MASK.load(Ordering::Acquire);
    let mut total = 0u64;
    for index in 0..THREADS {
        mask |= CPU_SEEN[index].load(Ordering::Acquire);
        total = total.saturating_add(ITERATIONS[index].load(Ordering::Acquire));
    }
    let distinct = mask.count_ones();
    let mut line = Line::new();
    line.text("smp-test: distinct_cpus=");
    line.number(distinct as u64);
    line.text(" mask=");
    line.number(mask as u64);
    line.text(" threads=");
    line.number(finished as u64);
    line.text(" iterations=");
    line.number(total);
    line.print();
    if finished == THREADS as u32 && distinct >= 2 && total != 0 {
        tiger_rt::print("smp-test: PASS\n");
        tiger_rt::exit(0);
    }
    tiger_rt::print("smp-test: FAIL not enough CPUs or threads\n");
    tiger_rt::exit(1)
}
