//! Child half of `smp-exit-test`.
//!
//! Four workers spin in Ring 3. The leader waits until all four have reported
//! running, gives the scheduler time to spread them across CPUs, then exits.
//! The kernel terminates the whole group while some workers can still be
//! executing, which is the teardown interleaving the parent stresses.

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU32, Ordering};

const THREADS: usize = 4;

tiger_rt::entry!(main);

static STARTED: AtomicU32 = AtomicU32::new(0);
static CPU_MASK: AtomicU32 = AtomicU32::new(0);

extern "C" fn worker(_arg: usize) -> ! {
    let cpu = tiger_rt::cpu_index();
    if cpu < 32 {
        CPU_MASK.fetch_or(1u32 << cpu, Ordering::Relaxed);
    }
    STARTED.fetch_add(1, Ordering::Release);
    let mut spin = 0u64;
    loop {
        for _ in 0..4096 {
            spin = core::hint::black_box(spin.wrapping_add(1));
        }
        let _ = tiger_rt::cpu_index();
    }
}

fn main() -> ! {
    for index in 0..THREADS {
        if tiger_rt::thread::spawn(worker, index).is_err() {
            tiger_rt::print("smp-exit-child: FAIL thread-create\n");
            tiger_rt::exit(2);
        }
    }
    let deadline = tiger_rt::time_ms().saturating_add(2_000);
    while STARTED.load(Ordering::Acquire) < THREADS as u32 {
        if tiger_rt::time_ms() >= deadline {
            tiger_rt::print("smp-exit-child: FAIL start-timeout\n");
            tiger_rt::exit(3);
        }
        let _ = tiger_rt::sleep(1);
    }
    // Let the four runnable threads reach different processors before the
    // leader takes the whole group down.
    let _ = tiger_rt::sleep(30);
    tiger_rt::exit(0)
}
