tiger_rt::entry!(main);
mod fpu_probe;
fn main() -> ! {
    tiger_rt::print(STARTED);
    // The loop performs no blocking/yield syscall. A peer that prints while
    // this is running can only have received a timer-driven preemption.
    let deadline = tiger_rt::time_ms().saturating_add(350);
    fpu_probe::begin(FP_PATTERN);
    let mut count = 0usize;
    while tiger_rt::time_ms() < deadline {
        for _ in 0..4096 { count = core::hint::black_box(count.wrapping_add(1)); }
    }
    core::hint::black_box(count);
    if !fpu_probe::check(FP_PATTERN) {
        tiger_rt::print("worker FPU isolation FAILED\n");
        tiger_rt::exit(4);
    }
    tiger_rt::print("worker FPU isolation PASS x87 XMM15\n");
    tiger_rt::print(COMPLETE);
    let _ = tiger_rt::sleep(30);
    tiger_rt::print(EXITING);
    tiger_rt::exit(0)
}
