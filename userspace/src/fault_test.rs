#![no_std]
#![no_main]
stoat_rt::entry!(main);
fn main() -> ! {
    stoat_rt::print("fault-test provoking supervisor page fault\n");
    // SAFETY: intentionally forbidden memory access, solely to prove that a
    // user fault terminates this process and leaves the kernel/desktop alive.
    unsafe {
        core::arch::asm!("mov rax, qword ptr [rax]", in("rax") 0xffff_ffff_8000_0000u64);
    }
    stoat_rt::exit(99)
}
