#![no_std]
#![no_main]
use tiger_rt::{self as rt, number as n};
rt::entry!(main);
fn check(ok: bool, message: &str) {
    if !ok {
        rt::print("syscall-test FAILED: ");
        rt::print(message);
        rt::print("\n");
        rt::exit(1);
    }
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
    const PATH: &str = "/home/tiger/Documents/userspace-check.txt";
    const BODY: &[u8] = b"TigerOS standalone Rust userspace filesystem roundtrip\n";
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
    rt::print("syscall-test PASS pointers filesystem allocation sleep ABI\n");
    rt::exit(0)
}
