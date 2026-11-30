//! Four Ring 3 threads repeatedly allocate, touch and release private pages.
//!
//! Every release frees frames while other CPUs may still hold translations for
//! them, so this is the userspace acceptance test for the deferred-frame TLB
//! barrier. Each worker records the logical CPUs it ran on and validates its
//! own page contents after writing them.

#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use tiger_rt::posix;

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

const SIGSEGV: usize = 11;
/// ABI 1.8: creates a COW child. Only a single-threaded leader is accepted.
const FORK: usize = 101;
const SIGACTION: usize = 94;
const MPROTECT: usize = 90;
const MUNMAP: usize = 91;
const MMAP: usize = 92;
const MADVISE: usize = 111;
const MADV_NORMAL: usize = 0;
const MADV_DONTNEED: usize = 4;
static TLB_PAGE: AtomicUsize = AtomicUsize::new(0);
static TLB_GENERATION: AtomicU32 = AtomicU32::new(0);
static TLB_STOP: AtomicU32 = AtomicU32::new(0);
static TLB_REVOKER_CPU: AtomicUsize = AtomicUsize::new(usize::MAX);
static TLB_ACCESSOR_CPU: AtomicUsize = AtomicUsize::new(usize::MAX);
static TLB_REVOKED: AtomicU32 = AtomicU32::new(0);
static TLB_TOUCHED: AtomicU32 = AtomicU32::new(0);
static TLB_ACCESSOR_DONE: AtomicU32 = AtomicU32::new(0);
static TLB_MPROTECT_OK: AtomicU32 = AtomicU32::new(0);
static TLB_ACCESSOR_CHOSEN: AtomicU32 = AtomicU32::new(0);
static TLB_HANDLED: AtomicU32 = AtomicU32::new(0);
/// Set when the warm-up write itself faults. That means the page was already
/// read-only, so a later fault would not prove a remote revocation.
static TLB_WARM_FAULT: AtomicU32 = AtomicU32::new(0);
/// The current attempt removes the VMA rather than only changing protection.
/// The signal handler must re-map a fresh page, because mprotect cannot repair
/// an address that is no longer covered by a VMA.
static TLB_UNMAPPED_MODE: AtomicU32 = AtomicU32::new(0);
/// The current mode replaces the leaf with a fresh MAP_FIXED page. The
/// accessor must land its store in the new frame; a stale translation would
/// write the old frame and leave the new page untouched.
static TLB_REPLACE_MODE: AtomicU32 = AtomicU32::new(0);
static TLB_PHASE: AtomicU32 = AtomicU32::new(0);
static TLB_ROLE: [AtomicU32; THREADS] = [const { AtomicU32::new(0) }; THREADS];
static PARK_CPU: [AtomicUsize; THREADS] = [const { AtomicUsize::new(usize::MAX) }; THREADS];

// --- fork/COW fixture -------------------------------------------------------
static COW_CHILD_CPU: AtomicUsize = AtomicUsize::new(usize::MAX);
static COW_PARENT_CPU: AtomicUsize = AtomicUsize::new(usize::MAX);
static COW_FAILURES: AtomicU32 = AtomicU32::new(0);

/// Regression for the post-syscall TLB barrier: a malformed address must be
/// rejected without publishing it to `invlpg` on this CPU or any AP. Before
/// the barrier was gated on a successful mapping operation, every failed
/// mprotect/munmap/madvise with a page length still broadcast the user's raw
/// address; non-canonical INVLPG is a no-op on Intel but is not uniform across
/// x86 implementations and is never a useful revocation. The pure madvise hint
/// is included because it never changes a leaf and must not start a shootdown
/// at all, even though the hint itself is accepted.
fn invalid_mapping_address_test() -> bool {
    const NONCANONICAL: usize = 0x0000_8000_0000_0000;
    let mut passed = true;
    for (number, third, label) in [(MPROTECT, 3, "mprotect"), (MUNMAP, 0, "munmap"), (MADVISE, MADV_DONTNEED, "madvise")] {
        // SAFETY: this intentionally passes a user-controlled invalid address;
        // the kernel must validate it and return an error rather than fault.
        let result = unsafe { tiger_rt::syscall(number, NONCANONICAL, 4096, third, 0) };
        if result >= 0 {
            tiger_rt::print("smp-mem-test: invalid-address FAIL ");
            tiger_rt::print(label);
            tiger_rt::print("\n");
            passed = false;
        }
    }
    // A no-op advice must not enter the single-page revocation path. Its return
    // value is policy, but reaching the next line proves the call returned
    // without an implementation-specific fault or a hang.
    // SAFETY: as above; this is a user address that is deliberately invalid.
    let _ = unsafe { tiger_rt::syscall(MADVISE, NONCANONICAL, 4096, MADV_NORMAL, 0) };
    if passed {
        tiger_rt::print("smp-mem-test: invalid-address PASS\n");
    }
    passed
}

fn cow_failure(reason: &str) {
    COW_FAILURES.fetch_add(1, Ordering::Relaxed);
    tiger_rt::print("smp-mem-test: COW FAIL ");
    tiger_rt::print(reason);
    tiger_rt::print("\n");
}

/// Stays runnable for a bounded interval without blocking. A forked child is
/// made runnable on the parent's CPU; if the parent immediately blocks on the
/// report pipe, that CPU runs the child before any other processor can be
/// rescheduled. Keeping the parent busy across a few scheduling ticks gives an
/// idle CPU the chance to pick the child up, which is what makes the COW write
/// genuinely cross-CPU rather than another run on the same processor.
fn stay_runnable_ms(ms: usize) {
    let until = tiger_rt::time_ms().saturating_add(ms);
    while tiger_rt::time_ms() < until {
        core::hint::spin_loop();
    }
}

/// Child half of one COW round. The parent has already signalled that the fork
/// exists; this writes the inherited page (which must fault and copy), reports
/// what it observes, and checks that the parent's later write never becomes
/// visible here.
fn cow_child(address: usize, go_read: usize, result_write: usize) -> ! {
    let mut signal = [0u8; 1];
    if posix::read(go_read, &mut signal) != Ok(1) {
        tiger_rt::exit(20);
    }
    let before = tiger_rt::cpu_index();
    // SAFETY: the page is inherited from the parent at the same virtual address
    // and stays mapped in this address space until this process exits.
    unsafe { (address as *mut u8).write_volatile(0x5a) };
    let after = tiger_rt::cpu_index();
    // A migration between the write and the sample is not a cross-CPU result.
    // This value must travel over the pipe: the child's copy of the data
    // segment is private after the fork, so a store to a static here would
    // never become visible to the parent.
    let cpu_byte = if before == after { before.saturating_add(1).min(255) as u8 } else { 0 };
    if posix::write(result_write, &[cpu_byte]) != Ok(1) {
        tiger_rt::exit(28);
    }
    // SAFETY: `address` is the inherited page, mapped at this address until
    // this process exits; offset 0 is inside its 4096 bytes.
    if unsafe { (address as *const u8).read_volatile() } != 0x5a {
        tiger_rt::exit(21);
    }
    // SAFETY: offset 1 of the same still-mapped inherited page.
    if unsafe { (address as *const u8).add(1).read_volatile() } != 0x11 {
        tiger_rt::exit(22);
    }
    // SAFETY: offset 4095 is the last byte of the same 4096-byte page.
    if unsafe { (address as *const u8).add(4095).read_volatile() } != 0xa5 {
        tiger_rt::exit(23);
    }
    if posix::write(result_write, &[1]) != Ok(1) {
        tiger_rt::exit(24);
    }
    if posix::read(go_read, &mut signal) != Ok(1) {
        tiger_rt::exit(25);
    }
    // SAFETY: the same inherited page, re-read after the child reports; it is
    // still mapped and offset 0 is inside it.
    if unsafe { (address as *const u8).read_volatile() } != 0x5a {
        tiger_rt::exit(26);
    }
    if posix::write(result_write, &[2]) != Ok(1) {
        tiger_rt::exit(27);
    }
    tiger_rt::exit(0)
}

/// One fork, one COW write on each side. Returns `Some(cross_cpu)` when the
/// round completed correctly, `None` when an assertion failed (already printed).
/// New pipes are created for every round: the parent closes the child's ends
/// after the fork, so they cannot be reused by a later round's child.
fn cow_round(page: &mut tiger_rt::Pages) -> Option<bool> {
    let (go_read, go_write) = match posix::pipe() {
        Ok(pair) => pair,
        Err(_) => {
            cow_failure("go-pipe");
            return None;
        }
    };
    let (result_read, result_write) = match posix::pipe() {
        Ok(pair) => pair,
        Err(_) => {
            cow_failure("report-pipe");
            let _ = posix::close(go_read);
            let _ = posix::close(go_write);
            return None;
        }
    };
    let address = page.as_mut_slice().as_mut_ptr() as usize;
    {
        let bytes = page.as_mut_slice();
        bytes[0] = 0xa5;
        bytes[1] = 0x11;
        bytes[4095] = 0xa5;
    }
    COW_CHILD_CPU.store(usize::MAX, Ordering::SeqCst);
    // SAFETY: FORK takes no arguments; it returns 0 in the child, the new pid
    // in the parent, or a negative error code.
    let forked = unsafe { tiger_rt::syscall(FORK, 0, 0, 0, 0) };
    if forked < 0 {
        cow_failure("fork");
        let _ = posix::close(go_read);
        let _ = posix::close(go_write);
        let _ = posix::close(result_read);
        let _ = posix::close(result_write);
        return None;
    }
    if forked == 0 {
        // The child uses the reading end of `go` and the writing end of the
        // report pipe; the parent's copies stay open in the parent only.
        let _ = posix::close(go_write);
        let _ = posix::close(result_read);
        cow_child(address, go_read, result_write)
    }
    let pid = forked as usize;
    // The child's ends belong to the child. Closing them here also makes the
    // report pipe reach EOF if the child dies before writing.
    let _ = posix::close(go_read);
    let _ = posix::close(result_write);
    let mut ok = true;
    // SAFETY: the page is private, writable and owned by this process. The
    // write after fork must trigger the COW fault and leave this side's copy.
    unsafe { (address as *mut u8).write_volatile(0xc3) };
    // Sample the CPU that actually performed the parent's COW write. The parent
    // may be migrated while it later waits on the pipes; that does not weaken
    // the cross-CPU proof, and requiring the post-wait CPU to equal the pre-fork
    // CPU made a legitimate migration look like a COW failure.
    let parent_cpu = tiger_rt::cpu_index();
    COW_PARENT_CPU.store(parent_cpu, Ordering::SeqCst);
    // SAFETY: the private page the parent just wrote through; offset 0 is
    // mapped and owned by this process.
    if unsafe { (address as *const u8).read_volatile() } != 0xc3 {
        cow_failure("parent-cow-value");
        ok = false;
    }
    if posix::write(go_write, &[1]) != Ok(1) {
        cow_failure("signal-child");
        ok = false;
    } else {
        // Give a second CPU the scheduling window in which to run the woken
        // child, so its COW fault happens there rather than back on this CPU.
        stay_runnable_ms(25);
        let mut cpu_byte = [0u8; 1];
        if posix::read(result_read, &mut cpu_byte) != Ok(1) {
            cow_failure("child-cpu-report");
            ok = false;
        } else if cpu_byte[0] == 0 {
            COW_CHILD_CPU.store(usize::MAX, Ordering::SeqCst);
        } else {
            COW_CHILD_CPU.store(usize::from(cpu_byte[0] - 1), Ordering::SeqCst);
        }
        let mut code = [0u8; 1];
        if posix::read(result_read, &mut code) != Ok(1) || code[0] != 1 {
            cow_failure("child-does-not-see-own-write");
            ok = false;
        }
        if posix::write(go_write, &[1]) != Ok(1) {
            cow_failure("signal-child-again");
            ok = false;
        } else if posix::read(result_read, &mut code) != Ok(1) || code[0] != 2 {
            cow_failure("parent-write-leaked-into-child");
            ok = false;
        }
    }
    match tiger_rt::wait(pid) {
        Ok(0) => {}
        Ok(status) => {
            cow_failure("child-status");
            tiger_rt::print("smp-mem-test: COW child status=");
            // A tiny decimal print keeps the failure attributable.
            let mut digits = [0u8; 4];
            let mut value = status.min(9999);
            let mut count = 0;
            if value == 0 {
                digits[0] = b'0';
                count = 1;
            }
            while value != 0 {
                digits[count] = b'0' + (value % 10) as u8;
                value /= 10;
                count += 1;
            }
            let mut text = [0u8; 5];
            for index in 0..count {
                text[index] = digits[count - 1 - index];
            }
            text[count] = b'\n';
            tiger_rt::print(core::str::from_utf8(&text[..count + 1]).unwrap_or(""));
            ok = false;
        }
        Err(_) => {
            cow_failure("wait");
            ok = false;
        }
    }
    // The child's write and its exit must not disturb this side's frame.
    let bytes = page.as_mut_slice();
    if bytes[0] != 0xc3 {
        cow_failure("parent-content-changed");
        ok = false;
    }
    if bytes[1] != 0x11 || bytes[4095] != 0xa5 {
        cow_failure("parent-pattern-changed");
        ok = false;
    }
    let _ = posix::close(go_write);
    let _ = posix::close(result_read);
    if !ok {
        return None;
    }
    let child_cpu = COW_CHILD_CPU.load(Ordering::SeqCst);
    Some(child_cpu != usize::MAX && child_cpu != parent_cpu)
}

/// Proves cross-CPU COW behaviour with real `fork` and a child process that is
/// unpinned by inheritance. The parent and child must start from the same
/// contents, each write must trigger its own private copy on whichever CPU runs
/// it, and neither copy may observe the other. Eight rounds are run so the
/// scheduler has several chances to place the child on a second CPU; at least
/// one round must actually do so, or the fixture reports that it could not
/// exercise the cross-CPU case rather than claiming a pass.
fn cow_test() -> bool {
    let mut page = match tiger_rt::Pages::allocate(1) {
        Ok(page) => page,
        Err(_) => {
            cow_failure("page-allocation");
            return false;
        }
    };
    let mut cross_rounds = 0u32;
    const ROUNDS: u32 = 8;
    for _ in 0..ROUNDS {
        if cow_round(&mut page) == Some(true) {
            cross_rounds += 1;
        }
    }
    let failures = COW_FAILURES.load(Ordering::Acquire);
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
        let _ = writeln!(
            buffer,
            "smp-mem-test: COW {} rounds={ROUNDS} cross_cpu={cross_rounds} failures={failures} parent_cpu={} child_cpu={}",
            if failures == 0 && cross_rounds > 0 { "PASS" } else { "FAIL" },
            COW_PARENT_CPU.load(Ordering::Acquire),
            COW_CHILD_CPU.load(Ordering::Acquire)
        );
        buffer.len
    };
    tiger_rt::print(core::str::from_utf8(&line[..text]).unwrap_or(""));
    failures == 0 && cross_rounds > 0
}

/// Raw five-argument SIGACTION. The normal runtime helper only exposes four
/// argument registers; this test needs the old-state output register to be
/// explicitly zero.
unsafe fn install_segv(handler: usize) -> i64 {
    let result: i64;
    // SAFETY: called before any signal is enabled, with an executable function
    // pointer and explicit zero mask/flags/old-state pointer.
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") SIGACTION as u64 => result,
            in("rdi") SIGSEGV as u64,
            in("rsi") handler as u64,
            in("rdx") 0u64,
            in("r10") 0u64,
            in("r8") 0u64,
        );
    }
    result
}

/// Raw six-argument MMAP used only to repair a genuinely unmapped test page.
/// The runtime helper exposes four argument registers, so this mirrors the
/// SIGACTION entry above and passes the full x86-64 syscall convention.
unsafe fn map_fixed_rw(addr: usize) -> i64 {
    const MAP_PRIVATE: u64 = 2;
    const MAP_FIXED: u64 = 0x10;
    const MAP_ANONYMOUS: u64 = 0x20;
    let result: i64;
    // SAFETY: the address is page-aligned and owned by the test reservation;
    // the kernel validates the fixed mapping and returns an error otherwise.
    unsafe {
        core::arch::asm!(
            "int 0x80",
            inlateout("rax") MMAP as u64 => result,
            in("rdi") addr as u64,
            in("rsi") 4096u64,
            in("rdx") 3u64,
            in("r10") MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS,
            in("r8") u64::MAX,
            in("r9") 0u64,
            lateout("rcx") _,
            lateout("r11") _,
        );
    }
    result
}

/// Repairs the page after a cross-CPU revocation fault. Returning from a
/// signal handler executes the kernel's SIGRETURN trampoline, which retries the
/// faulting store.
unsafe extern "C" fn tlb_segv(_signal: i32) {
    TLB_HANDLED.store(1, Ordering::SeqCst);
    let addr = TLB_PAGE.load(Ordering::Acquire);
    // SAFETY: the page remains owned by the main thread until this test joins.
    unsafe {
        if TLB_REPLACE_MODE.load(Ordering::Acquire) != 0 {
            // A fixed replacement clears the old leaf; a fault is expected and
            // the handler installs a fresh page so the worker can retry.
            let _ = map_fixed_rw(addr);
        } else if TLB_UNMAPPED_MODE.load(Ordering::Acquire) != 0 {
            let _ = map_fixed_rw(addr);
        } else {
            let _ = tiger_rt::syscall(MPROTECT, addr, 4096, 3, 0);
        }
    }
}

/// Accessor worker: waits for the revoker's syscall to return, records its CPU,
/// and writes the page. On a correct remote barrier this store faults, the
/// SIGSEGV handler repairs the page, and the retried store succeeds.
extern "C" fn tlb_accessor(_arg: usize) -> ! {
    let mut seen = 0u32;
    loop {
        while TLB_GENERATION.load(Ordering::Acquire) == seen && TLB_STOP.load(Ordering::Acquire) == 0 {
            core::hint::spin_loop();
        }
        if TLB_STOP.load(Ordering::Acquire) != 0 {
            tiger_rt::thread::exit(0);
        }
        seen = TLB_GENERATION.load(Ordering::Acquire);
        let touched_cpu = tiger_rt::cpu_index();
        let page = TLB_PAGE.load(Ordering::Acquire);
        // Cache a writable translation on this CPU before revocation. Without
        // this warm-up a write would page-walk to the read-only PTE and fault
        // even if the remote shootdown never happened, making the test pass for
        // the wrong reason.
        // SAFETY: `page` is the live allocation published by the revoker and
        // remains mapped until both TLB workers have joined.
        unsafe { (page as *mut u8).write_volatile(0x11) };
        if TLB_HANDLED.load(Ordering::Acquire) != 0 {
            TLB_WARM_FAULT.store(1, Ordering::Release);
        }
        TLB_ACCESSOR_CPU.store(touched_cpu, Ordering::Release);
        TLB_TOUCHED.store(seen, Ordering::Release);
        while TLB_REVOKED.load(Ordering::Acquire) != seen && TLB_STOP.load(Ordering::Acquire) == 0 {
            core::hint::spin_loop();
        }
        if TLB_STOP.load(Ordering::Acquire) != 0 {
            tiger_rt::thread::exit(0);
        }
        let revoker_cpu = TLB_REVOKER_CPU.load(Ordering::Acquire);
        if touched_cpu != revoker_cpu && TLB_ACCESSOR_CHOSEN.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            // Volatile prevents the compiler from eliding the store that proves
            // the remote protection change.
            // SAFETY: the page remains owned by this test and the allocation
            // outlives the accessor thread until it is joined.
            unsafe { (page as *mut u8).write_volatile(0x5a) };
            let after = tiger_rt::cpu_index();
            if after == touched_cpu {
                TLB_ACCESSOR_CPU.store(after, Ordering::Release);
                TLB_ACCESSOR_DONE.store(seen, Ordering::Release);
            } else {
                TLB_ACCESSOR_CPU.store(usize::MAX, Ordering::Release);
            }
        }
    }
}

fn tlb_revocation_test() -> bool {
    let mut page = match tiger_rt::Pages::allocate(1) {
        Ok(page) => page,
        Err(_) => {
            tiger_rt::print("smp-mem-test: TLB FAIL page allocation\n");
            TLB_PHASE.store(2, Ordering::Release);
            return false;
        }
    };
    let address = page.as_mut_slice().as_mut_ptr() as usize;
    TLB_PAGE.store(address, Ordering::Release);
    TLB_GENERATION.store(0, Ordering::Release);
    TLB_STOP.store(0, Ordering::Release);
    TLB_REVOKED.store(0, Ordering::Release);
    TLB_ACCESSOR_DONE.store(0, Ordering::Release);
    TLB_HANDLED.store(0, Ordering::Release);
    TLB_WARM_FAULT.store(0, Ordering::Release);
    TLB_REVOKER_CPU.store(usize::MAX, Ordering::Release);
    TLB_ACCESSOR_CPU.store(usize::MAX, Ordering::Release);
    TLB_PHASE.store(0, Ordering::Release);
    for role in &TLB_ROLE {
        role.store(0, Ordering::Release);
    }
    // SAFETY: the handler and page stay valid until both TLB workers join.
    if unsafe { install_segv(tlb_segv as *const () as usize) } < 0 {
        tiger_rt::print("smp-mem-test: TLB FAIL sigaction\n");
        TLB_PHASE.store(2, Ordering::Release);
        return false;
    }
    // Main performs the revoking syscall; an already-resident worker that was
    // last seen on another CPU performs the access. Main's own CPU is checked
    // before and after the syscall, so a migration cannot be mistaken for a
    // cross-CPU result.
    // Allocator workers have been observed to finish on CPU 0 even after the
    // workload recorded both CPUs. Give the scheduler a chance to place main on
    // the other CPU so the revoker and accessor are genuinely different CPUs.
    let deadline = tiger_rt::time_ms().saturating_add(3_000);
    let main_cpu = loop {
        let cpu = tiger_rt::cpu_index();
        if PARK_CPU.iter().any(|parked| {
            let parked = parked.load(Ordering::Acquire);
            parked != usize::MAX && parked != cpu
        }) {
            break cpu;
        }
        if tiger_rt::time_ms() >= deadline {
            tiger_rt::print("smp-mem-test: TLB FAIL no distributed workers\n");
            TLB_PHASE.store(2, Ordering::Release);
            return false;
        }
        let _ = tiger_rt::sleep(1);
    };
    let mut accessor = usize::MAX;
    for (index, parked) in PARK_CPU.iter().enumerate() {
        let cpu = parked.load(Ordering::Acquire);
        if cpu != usize::MAX && cpu != main_cpu {
            accessor = index;
            break;
        }
    }
    if accessor == usize::MAX {
        tiger_rt::print("smp-mem-test: TLB FAIL no distributed workers\n");
        TLB_PHASE.store(2, Ordering::Release);
        return false;
    }
    TLB_ROLE[accessor].store(2, Ordering::Release);
    TLB_PHASE.store(1, Ordering::Release);
    let mut passed = true;
    // Same accessor and faulting store for every protection/removal mode. RX
    // is included because an executable mapping is a separate W^X transition,
    // and the last mode removes the VMA entirely.
    let mut generation = 0u32;
    for (target_prot, unmap, replace, label) in [
        (1usize, false, false, "RW->RO"),
        (5usize, false, false, "RW->RX"),
        (0usize, false, false, "RW->NONE"),
        (0usize, true, false, "RW->unmapped"),
        (0usize, false, true, "fixed replacement"),
    ] {
        let mut mode_passed = false;
        let mut stale = false;
        for _attempt in 1..=5u32 {
            // Generations are monotonic across both modes. Reusing 1..=5 would
            // leave the accessor waiting on a value it had already consumed.
            generation = generation.wrapping_add(1);
            // Restore and commit writability between attempts and between
            // modes so the accessor's warm-up is always a successful writable
            // access. A discarded page is committed by this store.
            // SAFETY: the raw syscall wrapper requires a page-aligned user
            // address and length; both are supplied by this fixture.
            let _ = unsafe { tiger_rt::syscall(MPROTECT, address, 4096, 3, 0) };
            // SAFETY: `address` names the live, writable test page owned by
            // this process.
            unsafe { (address as *mut u8).write_volatile(0x33) };
            TLB_HANDLED.store(0, Ordering::Release);
            TLB_WARM_FAULT.store(0, Ordering::Release);
            TLB_UNMAPPED_MODE.store(u32::from(unmap), Ordering::Release);
            TLB_REPLACE_MODE.store(u32::from(replace), Ordering::Release);
            TLB_MPROTECT_OK.store(0, Ordering::Release);
            TLB_ACCESSOR_CHOSEN.store(0, Ordering::Release);
            TLB_REVOKER_CPU.store(usize::MAX, Ordering::Release);
            TLB_ACCESSOR_CPU.store(usize::MAX, Ordering::Release);
            TLB_TOUCHED.store(0, Ordering::Release);
            TLB_GENERATION.store(generation, Ordering::Release);
            let touch_wait = tiger_rt::time_ms().saturating_add(2_000);
            while TLB_TOUCHED.load(Ordering::Acquire) != generation && tiger_rt::time_ms() < touch_wait {
                let _ = tiger_rt::sleep(1);
            }
            if TLB_TOUCHED.load(Ordering::Acquire) != generation {
                tiger_rt::print("smp-mem-test: TLB FAIL accessor-not-touched\n");
                break;
            }
            let before = tiger_rt::cpu_index();
            let result = if replace {
                // A fixed anonymous mapping replaces the VMA and installs a new
                // zeroed frame. This is the frame-replacement case: the old PTE
                // must not survive on the accessor CPU.
                // SAFETY: the fixed address belongs to this test reservation;
                // the kernel validates the fixed mapping.
                let mapped = unsafe { map_fixed_rw(address) };
                if mapped != address as i64 {
                    tiger_rt::print("smp-mem-test: TLB FAIL fixed-map\n");
                    break;
                }
                mapped
            } else if unmap {
                // A real present->unmapped transition removes the VMA. The
                // signal handler installs a fresh fixed page so the retried
                // store can complete; a stale accessor instead writes the old
                // (now unmapped) frame and produces no fault.
                // SAFETY: the wrapper's arguments are page-aligned and refer
                // to this fixture's live allocation.
                unsafe { tiger_rt::syscall(MUNMAP, address, 4096, 0, 0) }
            } else {
                // SAFETY: the wrapper's arguments are page-aligned and refer
                // to this fixture's live allocation.
                unsafe { tiger_rt::syscall(MPROTECT, address, 4096, target_prot, 0) }
            };
            let after = tiger_rt::cpu_index();
            let revoker_cpu = if before == after { before } else { usize::MAX };
            TLB_REVOKER_CPU.store(revoker_cpu, Ordering::Release);
            let completed = if replace { result == address as i64 } else { result == 0 };
            TLB_MPROTECT_OK.store(completed as u32, Ordering::Release);
            TLB_REVOKED.store(generation, Ordering::Release);
            let wait = tiger_rt::time_ms().saturating_add(2_000);
            while TLB_ACCESSOR_DONE.load(Ordering::Acquire) != generation && tiger_rt::time_ms() < wait {
                let _ = tiger_rt::sleep(1);
            }
            if TLB_ACCESSOR_DONE.load(Ordering::Acquire) != generation {
                // A migration between the warm-up and the post-revocation store
                // is not a result. Restore writability and try another window.
                // SAFETY: the wrapper's arguments are page-aligned and refer
                // to this fixture's live allocation.
                let _ = unsafe { tiger_rt::syscall(MPROTECT, address, 4096, 3, 0) };
                continue;
            }
            if TLB_MPROTECT_OK.load(Ordering::Acquire) == 0 {
                tiger_rt::print("smp-mem-test: TLB FAIL mprotect\n");
                break;
            }
            let accessor_cpu = TLB_ACCESSOR_CPU.load(Ordering::Acquire);
            if revoker_cpu == usize::MAX || accessor_cpu == usize::MAX || revoker_cpu == accessor_cpu {
                // Both halves happened to run on the same CPU; that is not a
                // cross-CPU result, so restore writability and try again.
                // SAFETY: the wrapper's arguments are page-aligned and refer
                // to this fixture's live allocation.
                let _ = unsafe { tiger_rt::syscall(MPROTECT, address, 4096, 3, 0) };
                continue;
            }
            if TLB_WARM_FAULT.load(Ordering::Acquire) != 0 {
                tiger_rt::print("smp-mem-test: TLB FAIL warm-up fault\n");
                break;
            }
            if replace {
                // The new page must contain the accessor's marker. If the
                // accessor wrote through a stale translation, its store landed
                // in the old frame and this fresh page remains zero.
                // SAFETY: the mapping is live and owned by this test until the
                // final unmap/drop.
                let observed = unsafe { (address as *const u8).read_volatile() };
                if observed == 0x5a {
                    mode_passed = true;
                } else {
                    stale = true;
                }
            } else if TLB_HANDLED.load(Ordering::Acquire) != 0 {
                mode_passed = true;
            } else {
                // The accessor's write succeeded without a fault after a
                // completed protection change on another CPU.
                stale = true;
            }
            break;
        }
        if !mode_passed {
            if stale {
                tiger_rt::print("smp-mem-test: TLB FAIL no fault\n");
            }
            tiger_rt::print("smp-mem-test: TLB FAIL cross-CPU revocation\n");
            passed = false;
            break;
        }
        match label {
            "RW->RO" => tiger_rt::print("smp-mem-test: TLB PASS cross-CPU RW->RO fault\n"),
            "RW->RX" => tiger_rt::print("smp-mem-test: TLB PASS cross-CPU RW->RX fault\n"),
            "RW->NONE" => tiger_rt::print("smp-mem-test: TLB PASS cross-CPU RW->NONE fault\n"),
            "fixed replacement" => tiger_rt::print("smp-mem-test: TLB PASS cross-CPU fixed replacement\n"),
            _ => tiger_rt::print("smp-mem-test: TLB PASS cross-CPU unmapped fault\n"),
        }
    }
    TLB_REPLACE_MODE.store(0, Ordering::Release);
    TLB_STOP.store(1, Ordering::Release);
    TLB_PHASE.store(2, Ordering::Release);
    if passed {
        let samples = tlb_barrier_cycles(address);
        print_tlb_benchmark(&samples);
    }
    passed
}

/// Raw TSC delta for one completed mapping barrier. The TSC is a guest clock;
/// under TCG it is useful for relative comparison only, not hardware latency.
fn tlb_barrier_cycles(address: usize) -> [u64; 32] {
    let mut samples = [0u64; 32];
    for sample in &mut samples {
        // The store makes the page present and writable before the measured
        // protection change; the restore is outside the timed interval.
        // SAFETY: this is the live test page and the raw syscall wrapper takes
        // the same page-aligned arguments as the earlier modes.
        unsafe { (address as *mut u8).write_volatile(0x33) };
        // SAFETY: RDTSC is available on x86-64 and has no memory effects; it is
        // used only as a relative guest-cycle timestamp.
        let start = unsafe { core::arch::x86_64::_rdtsc() };
        // SAFETY: page-aligned user range owned by this test.
        let _ = unsafe { tiger_rt::syscall(MPROTECT, address, 4096, 1, 0) };
        // SAFETY: RDTSC is available on x86-64 and has no memory effects.
        let end = unsafe { core::arch::x86_64::_rdtsc() };
        *sample = end.wrapping_sub(start);
        // SAFETY: restore writability for the next sample.
        let _ = unsafe { tiger_rt::syscall(MPROTECT, address, 4096, 3, 0) };
    }
    samples.sort_unstable();
    samples
}

fn print_tlb_benchmark(samples: &[u64; 32]) {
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
        let _ = writeln!(buffer, "smp-mem-test: TLB barrier cycles min={} median={} p95={}", samples[0], samples[16], samples[30]);
        buffer.len
    };
    tiger_rt::print(core::str::from_utf8(&line[..text]).unwrap_or(""));
}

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
    PARK_CPU[index].store(tiger_rt::cpu_index(), Ordering::Release);
    FINISHED.fetch_add(1, Ordering::Release);
    // Keep the already-distributed workers alive for the cross-CPU revocation
    // phase. The main thread chooses one revoker and leaves the others as
    // accessor candidates, so the test does not depend on the scheduler moving
    // a newly created thread to the second CPU.
    while TLB_PHASE.load(Ordering::Acquire) == 0 {
        let _ = tiger_rt::sleep(1);
    }
    if TLB_ROLE[index].load(Ordering::Acquire) == 2 {
        tlb_accessor(0);
    }
    while TLB_PHASE.load(Ordering::Acquire) != 2 {
        let _ = tiger_rt::sleep(1);
    }
    tiger_rt::thread::exit(0)
}

fn main() -> ! {
    if !invalid_mapping_address_test() {
        tiger_rt::print("smp-mem-test: FAIL invalid-address\n");
        tiger_rt::exit(1);
    }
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
    let wait = tiger_rt::time_ms().saturating_add(5_000);
    while FINISHED.load(Ordering::Acquire) != THREADS as u32 && tiger_rt::time_ms() < wait {
        let _ = tiger_rt::sleep(1);
    }
    let mut total = 0u64;
    for rounds in &ROUNDS_DONE {
        total = total.saturating_add(rounds.load(Ordering::Acquire));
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
        let _ = writeln!(
            buffer,
            "smp-mem-test: distinct_cpus={} mask={} threads={} rounds={} errors={}",
            distinct, mask, finished, total, errors
        );
        buffer.len
    };
    tiger_rt::print(core::str::from_utf8(&line[..text]).unwrap_or(""));
    let tlb_ok = if finished == THREADS as u32 {
        // Let unrelated boot-time SMP acceptance processes finish first. A
        // context switch to another address space also flushes this CPU's TLB;
        // without a quiet window the revocation fixture can pass on that
        // incidental flush instead of proving the barrier under test.
        let _ = tiger_rt::sleep(2_500);
        tlb_revocation_test()
    } else {
        TLB_PHASE.store(2, Ordering::Release);
        false
    };
    for tid in tids {
        if tiger_rt::thread::join(tid).is_err() {
            tiger_rt::print("smp-mem-test: FAIL thread-join\n");
            tiger_rt::exit(1);
        }
    }
    // `fork` is accepted only from a single-threaded leader, so the COW fixture
    // runs after the workers have joined. At this point the other CPU is idle,
    // which lets the forked child actually run (and fault its COW page) on a
    // processor other than this one. The child inherits this trusted test's
    // unpinned status; the fixture fails if no round is genuinely cross-CPU.
    let _ = tiger_rt::sleep(50);
    let cow_ok = cow_test();
    if !cow_ok {
        tiger_rt::print("smp-mem-test: FAIL cow\n");
    }
    if finished == THREADS as u32 && total == ROUNDS * THREADS as u64 && errors == 0 && distinct >= 2 && tlb_ok && cow_ok {
        tiger_rt::print("smp-mem-test: PASS\n");
        tiger_rt::exit(0);
    }
    tiger_rt::print("smp-mem-test: FAIL\n");
    tiger_rt::exit(1)
}
