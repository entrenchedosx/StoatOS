#![no_std]
#![no_main]
use stoat_rt::{self as rt, number as n};
rt::entry!(main);
fn check(ok: bool, message: &str) {
    if !ok {
        rt::print("syscall-test FAILED: ");
        rt::print(message);
        rt::print("\n");
        rt::exit(1);
    }
}

/// Six-argument form used only by the malformed-range probes below. The ABI
/// passes arguments five and six in r8/r9; `rt::syscall` exposes the common
/// four-argument form used by ordinary callers.
///
/// # Safety
/// The caller must satisfy the callee's pointer contract or deliberately pass
/// an invalid numeric range, as these probes do.
unsafe fn syscall6(number: usize, a: usize, b: usize, c: usize, d: usize, e: usize, f: usize) -> i64 {
    let result: i64;
    // SAFETY: int 0x80 preserves all GPRs except rax; the caller owns the
    // operation-specific pointer/range contract.
    unsafe {
        core::arch::asm!("int 0x80", inlateout("rax") number as i64 => result,
            in("rdi") a, in("rsi") b, in("rdx") c, in("r10") d, in("r8") e, in("r9") f);
    }
    result
}
fn main() -> ! {
    check(rt::version() == Ok(rt::ABI_VERSION), "ABI version");
    check(rt::pid() > 0, "PID");
    let mut stdin = [0u8; 16];
    check(rt::read_input(&mut stdin) == Err(rt::Error(-11)), "empty stdin");
    // SAFETY: deliberately invalid addresses exercise the kernel validator;
    // rejected writes must have no effect, including across page boundaries.
    unsafe {
        check(rt::syscall(n::WRITE, 0, 1, 0, 0) < 0, "null pointer");
        check(rt::syscall(n::WRITE, 0xffff_ffff_8000_0000, 32, 0, 0) < 0, "supervisor pointer");
        check(rt::syscall(n::WRITE, usize::MAX - 3, 8, 0, 0) < 0, "pointer overflow");
        check(rt::syscall(n::WRITE, 0x0000_8000_0000_0000, 1, 0, 0) < 0, "noncanonical pointer");
        check(rt::syscall(usize::MAX, 0, 0, 0, 0) < 0, "unknown syscall");
        check(rt::syscall(n::READ_INPUT, 0, 1, 0, 0) == -14, "invalid stdin output");
    }
    let mut pages = rt::Pages::allocate(2).unwrap_or_else(|_| rt::exit(2));
    check(pages.as_slice().iter().all(|b| *b == 0), "zeroed allocation");
    pages.as_mut_slice()[4095] = 77;
    pages.as_mut_slice()[4096] = 88;
    check(pages.as_slice()[4095..4097] == [77, 88], "writable pages");
    let boundary = pages.as_slice().as_ptr() as usize + 8191;
    // SAFETY: the two-byte buffer crosses from owned pages into an unmapped
    // guard; the complete range must be validated before any copy.
    unsafe {
        check(rt::syscall(n::WRITE, boundary, 2, 0, 0) < 0, "cross-page pointer");
    }
    let allocation = pages.as_slice().as_ptr() as usize;
    // Malformed but well-formed-length ABI records and impossible ranges must
    // return an error, not abort the kernel in a slice or arithmetic panic.
    // These calls deliberately exercise the parsers after the pointer checks.
    unsafe {
        use rt::protocol::abi::syscall as sys;
        const MAP_PRIVATE_ANON: usize = 2 | 0x20;
        const MAP_MAYMOVE_FIXED: usize = 1 | 0x10;
        let huge_page_range = usize::MAX & !4095;
        check(syscall6(sys::MMAP as usize, 0, usize::MAX - 4095, 0, MAP_PRIVATE_ANON, usize::MAX, 0) < 0, "mmap overflowing length");
        check(syscall6(sys::MMAP as usize, 0x1000, 4096, 7, MAP_PRIVATE_ANON, usize::MAX, 0) < 0, "mmap W^X");
        check(syscall6(sys::MMAP as usize, 0, 4096, 0, 0, usize::MAX, 0) < 0, "mmap missing access mode");
        check(syscall6(sys::MREMAP as usize, allocation, 4096, huge_page_range, 0, 0, 0) < 0, "mremap huge new length");
        check(
            syscall6(sys::MREMAP as usize, allocation, 4096, 4096, MAP_MAYMOVE_FIXED, allocation, 0) < 0,
            "mremap overlapping fixed destination",
        );
        check(rt::syscall(sys::MPROTECT as usize, allocation, huge_page_range, 1, 0) < 0, "mprotect huge range");
        check(rt::syscall(sys::MUNMAP as usize, allocation, huge_page_range, 0, 0) < 0, "munmap huge range");
        check(
            rt::syscall(sys::MADVISE as usize, allocation, huge_page_range, rt::protocol::abi::advice::MADV_DONTNEED as usize, 0) < 0,
            "madvise huge range",
        );
        let mut altstack = [0u8; 24];
        altstack[8..12].copy_from_slice(&i32::MAX.to_le_bytes());
        check(rt::syscall(sys::SIGALTSTACK as usize, altstack.as_mut_ptr() as usize, 0, 0, 0) < 0, "sigaltstack flags");
        check(rt::syscall(sys::SIGALTSTACK as usize, 0, 1, 0, 0) < 0, "sigaltstack old pointer");
        check(rt::syscall(sys::SHM_OPEN as usize, 0, usize::MAX, 0, 0) < 0, "shm name length");
        check(rt::syscall(sys::SHM_TRUNCATE as usize, 0xffff, usize::MAX, 0, 0) < 0, "shm truncate fd");
        check(rt::syscall(sys::SOCKET as usize, usize::MAX, usize::MAX, usize::MAX, 0) < 0, "socket domain");
        check(rt::syscall(sys::SENDMSG as usize, 0xffff, 0, 0, 0) < 0, "sendmsg fd");
        check(rt::syscall(sys::EPOLL_WAIT as usize, 0xffff, 0, 0, 0) < 0, "epoll_wait fd");
        check(rt::syscall(n::WINDOW_CREATE, 0, 0, 0, 0) < 0, "window_create size");
        check(rt::syscall(n::WINDOW_CREATE, 0, 112, 0, 0) < 0, "window_create pointer");
        check(rt::syscall(n::SURFACE_MAP, 0xffff, 0, 0, 0) < 0, "surface_map handle");
        check(rt::syscall(n::SYSTEM_INFO, 0, usize::MAX, 0, 0) < 0, "system_info length");
        check(rt::syscall(n::READ_AT, 0, 0, 0, 0) < 0, "read_at record size");
        check(rt::syscall(n::WRITE_AT, 0, 0, 0, 0) < 0, "write_at record size");
        check(rt::syscall(n::READ_FILE, 0, 0, 0, usize::MAX) < 0, "read_file length");
        check(rt::syscall(n::WRITE_FILE, 0, 0, 0, usize::MAX) < 0, "write_file length");
    }
    drop(pages);
    // SAFETY: use-after-free and double-free probes pass numeric stale
    // addresses only; the kernel must reject both without dereferencing them.
    unsafe {
        check(rt::syscall(n::WRITE, allocation, 1, 0, 0) == -14, "unmapped allocation");
        check(rt::syscall(n::FREE, allocation, 2, 0, 0) == -22, "double free rejected");
    }
    for _ in 0..128 {
        let mut recycled = rt::Pages::allocate(2).unwrap_or_else(|_| rt::exit(5));
        check(recycled.as_slice().as_ptr() as usize == allocation, "allocation address reuse");
        check(recycled.as_slice().iter().all(|b| *b == 0), "recycled pages zeroed");
        recycled.as_mut_slice()[0] = 0xa5;
        drop(recycled);
    }
    const PATH: &str = "/home/stoat/Documents/userspace-check.txt";
    const BODY: &[u8] = b"StoatOS standalone Rust userspace filesystem roundtrip\n";
    check(rt::write_file(PATH, BODY).is_ok(), "file write");
    // SAFETY: destination is deliberately read-only; the kernel must check
    // write permission and reject the operation before copying any bytes.
    unsafe {
        check(
            rt::syscall(n::READ_FILE, PATH.as_ptr() as usize, PATH.len(), BODY.as_ptr() as usize, BODY.len()) == -14,
            "readonly output pointer",
        );
    }
    let mut output = [0u8; 128];
    check(rt::read_file(PATH, &mut output[..1]) == Err(rt::Error(-22)), "file output capacity");
    let read = rt::read_file(PATH, &mut output).unwrap_or(0);
    check(read == BODY.len() && &output[..read] == BODY, "file read");
    check(rt::remove(PATH).is_ok(), "file delete");
    check(rt::read_file(PATH, &mut output).is_err(), "deleted file absent");
    let start = rt::time_ms();
    check(rt::sleep(25).is_ok(), "sleep");
    check(rt::time_ms() >= start + 25, "sleep deadline");
    let child = rt::spawn("/bin/fault-test.elf").unwrap_or_else(|_| rt::exit(3));
    check(rt::wait(child) == Ok(142), "spawn wait fault containment");
    let late_child = rt::spawn("/bin/fault-test.elf").unwrap_or_else(|_| rt::exit(6));
    let _ = rt::sleep(50);
    check(rt::wait(late_child) == Ok(142), "wait after child memory cleanup");
    for (path, status) in [
        ("/bin/fault-null.elf", 142),
        ("/bin/fault-write.elf", 142),
        ("/bin/fault-nx.elf", 142),
        ("/bin/fault-syscall.elf", 134),
        ("/bin/fault-privileged.elf", 141),
    ] {
        let child = rt::spawn(path).unwrap_or_else(|_| rt::exit(7));
        check(rt::wait(child) == Ok(status), path);
    }
    rt::print("isolation probes PASS null write NX syscall privileged\n");
    rt::print("panic-safety probes PASS mmap mremap mprotect munmap madvise sigaltstack shm socket gui abi\n");
    rt::print("syscall-test PASS pointers filesystem allocation sleep ABI\n");
    rt::exit(0)
}
