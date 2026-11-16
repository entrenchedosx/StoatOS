//! Four Ring 3 threads repeatedly allocate, touch and release private pages.
//!
//! Every release frees frames while other CPUs may still hold translations for
//! them, so this is the userspace acceptance test for the deferred-frame TLB
//! barrier. Each worker records the logical CPUs it ran on and validates its
//! own page contents after writing them.

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const THREADS: usize = 4;
// The workload must outlive at least one scheduler redistribution window. The
// original 150 rounds could finish on the first AP before the BSP timer had a
// chance to place a worker on CPU 0, making the test report
// `distinct_cpus=1` without exercising the intended second CPU. `smp-test`
// uses a 500 ms CPU-bound window for the same reason.
const ROUNDS: u64 = 600;
const PAGES: usize = 4;

tiger_rt::entry!(main);

static START: AtomicU32 = AtomicU32::new(0);
static FINISHED: AtomicU32 = AtomicU32::new(0);
static ERRORS: AtomicU32 = AtomicU32::new(0);
static CPU_MASK: AtomicU32 = AtomicU32::new(0);
static CPU_SEEN: [AtomicU32; THREADS] = [const { AtomicU32::new(0) }; THREADS];
static ROUNDS_DONE: [AtomicU64; THREADS] = [const { AtomicU64::new(0) }; THREADS];

fn record(index: usize, cpu: usize) {
    if cpu < 32 {
        let bit = 1u32 << cpu;
        CPU_SEEN[index].fetch_or(bit, Ordering::Relaxed);
        CPU_MASK.fetch_or(bit, Ordering::Relaxed);
    }
}

extern "C" fn worker(arg: usize) -> ! {
    let index = arg.min(THREADS - 1);
    record(index, tiger_rt::cpu_index());
    while START.load(Ordering::Acquire) == 0 {
        core::hint::spin_loop();
    }
    let mut completed = 0u64;
    for round in 0..ROUNDS {
        let mut pages = match tiger_rt::Pages::allocate(PAGES) {
            Ok(pages) => pages,
            Err(_) => {
                ERRORS.fetch_add(1, Ordering::Relaxed);
                break;
            }
        };
        let tag = (index as u8).wrapping_mul(17).wrapping_add(round as u8) | 1;
        for byte in pages.as_mut_slice() {
            *byte = tag;
        }
        for byte in pages.as_slice() {
            if *byte != tag {
                ERRORS.fetch_add(1, Ordering::Relaxed);
                break;
            }
        }
        drop(pages);
        completed += 1;
        if round % 8 == 0 {
            record(index, tiger_rt::cpu_index());
        }
    }
    ROUNDS_DONE[index].store(completed, Ordering::Release);
    record(index, tiger_rt::cpu_index());
    FINISHED.fetch_add(1, Ordering::Release);
    tiger_rt::thread::exit(0)
}

fn main() -> ! {
    let mut tids = [0usize; THREADS];
    for (index, slot) in tids.iter_mut().enumerate() {
        match tiger_rt::thread::spawn(worker, index) {
            Ok(tid) => *slot = tid,
            Err(_) => {
                tiger_rt::print("smp-mem-test: FAIL thread-create\n");
                tiger_rt::exit(1);
            }
        }
    }
    let main_cpu = tiger_rt::cpu_index();
    record(0, main_cpu);
    START.store(1, Ordering::Release);
    // Let the scheduler redistribute the workers before the measured work can
    // finish entirely on the AP that accepted the initial spawn.
    tiger_rt::thread::yield_now();
    // Workers run in parallel; the main thread sleeps so it does not keep one
    // CPU busy merely waiting. The window is long enough for the BSP timer to
    // take a worker, as it does for the 500 ms `smp-test` workload.
    let _ = tiger_rt::sleep(900);
    let mut total = 0u64;
    for (index, tid) in tids.iter().enumerate() {
        if tiger_rt::thread::join(*tid).is_err() {
            tiger_rt::print("smp-mem-test: FAIL thread-join\n");
            tiger_rt::exit(1);
        }
        total = total.saturating_add(ROUNDS_DONE[index].load(Ordering::Acquire));
    }
    let finished = FINISHED.load(Ordering::Acquire);
    let errors = ERRORS.load(Ordering::Acquire);
    let mask = CPU_MASK.load(Ordering::Acquire);
    let distinct = mask.count_ones();
    let mut line = [0u8; 160];
    let text = {
        use core::fmt::Write;
        struct Buffer<'a> {
            bytes: &'a mut [u8],
            len: usize,
        }
        impl core::fmt::Write for Buffer<'_> {
            fn write_str(&mut self, text: &str) -> core::fmt::Result {
                let end = self.len + text.len();
                if end > self.bytes.len() {
                    return Err(core::fmt::Error);
                }
                self.bytes[self.len..end].copy_from_slice(text.as_bytes());
                self.len = end;
                Ok(())
            }
        }
        let mut buffer = Buffer { bytes: &mut line, len: 0 };
        let _ = write!(
            buffer,
            "smp-mem-test: distinct_cpus={} mask={} threads={} rounds={} errors={}\n",
            distinct, mask, finished, total, errors
        );
        buffer.len
    };
    tiger_rt::print(core::str::from_utf8(&line[..text]).unwrap_or(""));
    if finished == THREADS as u32 && total == ROUNDS * THREADS as u64 && errors == 0 && distinct >= 2 {
        tiger_rt::print("smp-mem-test: PASS\n");
        tiger_rt::exit(0);
    }
    tiger_rt::print("smp-mem-test: FAIL\n");
    tiger_rt::exit(1)
}
