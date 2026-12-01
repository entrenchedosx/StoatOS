// Intentionally hostile operations, each compiled as a distinct ELF. Inline
// assembly expresses forbidden accesses without constructing invalid Rust
// references, so an observed fault tests hardware isolation rather than UB.
stoat_rt::entry!(main);
fn main() -> ! {
    stoat_rt::print("isolation probe started\n");
    match MODE {
        0 => {
            // SAFETY: intentional user null-page fault; parent expects PF14.
            unsafe { core::arch::asm!("mov rax, qword ptr [rax]", in("rax") 0u64); }
        }
        1 => {
            // SAFETY: intentional write to this ELF's RX text page. No Rust
            // pointer is dereferenced; the CPU must report a protection PF.
            unsafe { core::arch::asm!("mov byte ptr [rax], 0", in("rax") 0x0040_0000u64); }
        }
        2 => {
            let mut pages = stoat_rt::Pages::allocate(1).unwrap_or_else(|_| stoat_rt::exit(98));
            pages.as_mut_slice()[0] = 0xc3; // RET, if execution were permitted.
            let address = pages.as_slice().as_ptr() as usize;
            // SAFETY: intentional execution from a private RW+NX page; if
            // NX works, CALL faults before RET can execute.
            unsafe { core::arch::asm!("call rax", in("rax") address, clobber_abi("C")); }
        }
        3 => {
            // SAFETY: unsupported fast syscall must trap as UD6 because SCE
            // is disabled; only the int80 gate is part of this ABI.
            unsafe { core::arch::asm!("syscall", out("rcx") _, out("r11") _); }
        }
        4 => {
            // SAFETY: deliberate privileged instruction at CPL3/IOPL0; GP13
            // must terminate this process without changing kernel IF.
            unsafe { core::arch::asm!("cli"); }
        }
        _ => stoat_rt::exit(97),
    }
    stoat_rt::print("isolation probe FAILED: operation unexpectedly returned\n");
    stoat_rt::exit(99)
}
