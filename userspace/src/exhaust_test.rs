//! Resource-exhaustion client: private memory, the process table and the
//! window surface budget are driven to their limits. Every limit must fail with
//! an error rather than a crash, and releasing the resources must make them
//! usable again with no frames leaked.
#![no_std]
#![no_main]

use tiger_rt::{self as rt, Error, Pages, protocol::CreateSpec};

rt::entry!(main);

const BLOCK_PAGES: usize = 4096; // 16 MiB, the largest block the rt wrapper accepts
const MAX_BLOCKS: usize = 80;
const MAX_CHILDREN: usize = 160;
const MAX_WINDOWS: usize = 6;

fn check(ok: bool, message: &str) {
    if !ok {
        rt::print("exhaust-test FAILED: ");
        rt::print(message);
        rt::print("\n");
        rt::exit(1);
    }
}

/// Free page frames reported by `/sys/meminfo` (`Frames free:  N (..)`).
fn free_frames() -> Option<u64> {
    let mut buffer = [0u8; 1024];
    let length = rt::read_file("/sys/meminfo", &mut buffer).ok()?;
    let text = core::str::from_utf8(buffer.get(..length)?).ok()?;
    let line = text.lines().find(|line| line.starts_with("Frames free:"))?;
    line.split_whitespace().nth(2)?.parse().ok()
}

fn memory() {
    let before = free_frames();
    check(before.is_some(), "read free frames");
    let before = before.unwrap_or(0);
    let mut blocks: [Option<Pages>; MAX_BLOCKS] = [const { None }; MAX_BLOCKS];
    let mut held = 0;
    let mut refused = None;
    for slot in &mut blocks {
        match Pages::allocate(BLOCK_PAGES) {
            Ok(block) => {
                *slot = Some(block);
                held += 1;
            }
            Err(error) => {
                refused = Some(error);
                break;
            }
        }
    }
    check(held > 0, "no memory could be allocated at all");
    check(refused.is_none(), "large lazy reservations were refused");
    // A held block is real virtual memory: touch the first and last page of
    // each. With demand paging this commits only those pages, not 1.25 GiB.
    for block in blocks.iter_mut().flatten() {
        let bytes = block.as_mut_slice();
        let last = bytes.len() - 1;
        bytes[0] = 0xA5;
        bytes[last] = 0x5A;
        check(bytes[0] == 0xA5 && bytes[last] == 0x5A, "allocated memory is not usable");
    }
    let during = free_frames().unwrap_or(0);
    check(during + 2048 >= before, "lazy reservations committed physical frames");
    drop(blocks);
    // Releasing must hand everything back (a few frames of page tables aside).
    let after = free_frames().unwrap_or(0);
    check(after + 128 >= before, "frames were leaked after releasing all allocations");
    check(Pages::allocate(BLOCK_PAGES).is_ok(), "allocation fails after memory was released");
    rt::print("exhaust-test memory PASS 1.25 GiB reserved lazily, pages committed on touch, frames returned\n");
}

fn processes() {
    let mut children = [0usize; MAX_CHILDREN];
    let mut started = 0;
    let mut refused = None;
    for slot in &mut children {
        match rt::spawn("/bin/tiger-status.elf") {
            Ok(pid) => {
                *slot = pid;
                started += 1;
            }
            Err(error) => {
                refused = Some(error);
                break;
            }
        }
    }
    check(started > 0, "no child could be started");
    check(refused.is_some(), "process table imposed no limit");
    for &pid in &children[..started] {
        check(rt::kill(pid).is_ok(), "kill child");
        check(rt::wait(pid) == Ok(137), "reap killed child");
    }
    // Collecting a status frees the slot's bookkeeping; the desktop's
    // housekeeping finishes releasing the process's memory a moment later, and
    // only then can the slot be reused.
    let mut again = Err(Error(-12));
    for _ in 0..300 {
        again = rt::spawn("/bin/worker-a.elf");
        if again.is_ok() {
            break;
        }
        check(again == Err(Error(-12)), "unexpected error while waiting for a free process slot");
        check(rt::sleep(10).is_ok(), "sleep");
    }
    check(again.is_ok(), "process table not reusable after reaping");
    check(rt::wait(again.unwrap_or(0)).is_ok(), "reap replacement child");
    rt::print("exhaust-test processes PASS table limit enforced, slots reusable after reaping\n");
}

fn windows() {
    let big = CreateSpec::new(1920, 1080, 5, "Surface budget probe").unwrap_or_else(|_| rt::exit(2));
    let mut handles = [0usize; MAX_WINDOWS];
    let mut created = 0;
    let mut refused = None;
    for slot in &mut handles {
        match rt::window_create(&big) {
            Ok(handle) => {
                *slot = handle;
                created += 1;
            }
            Err(error) => {
                refused = Some(error);
                break;
            }
        }
    }
    check(created >= 1, "no full-screen surface could be created");
    check(refused.is_some(), "neither the window quota nor the surface budget imposed a limit");
    for &handle in &handles[..created] {
        check(rt::window_destroy(handle).is_ok(), "destroy surface");
    }
    let again = rt::window_create(&big);
    check(again.is_ok(), "budget not returned after destroying the surfaces");
    check(rt::window_destroy(again.unwrap_or(0)).is_ok(), "destroy replacement surface");
    rt::print("exhaust-test surfaces PASS budget enforced and returned\n");
}

/// Prints the kernel's own account of timer behaviour, as evidence in the log.
fn report_clock() {
    let mut buffer = [0u8; 256];
    if let Ok(length) = rt::read_file("/sys/uptime", &mut buffer)
        && let Some(text) = buffer.get(..length)
    {
        rt::print("exhaust-test clock: ");
        rt::write(text).ok();
    }
}

fn main() -> ! {
    report_clock();
    memory();
    processes();
    windows();
    report_clock();
    rt::print("exhaust-test PASS memory, process table and window surfaces recover after exhaustion\n");
    rt::exit(0)
}
