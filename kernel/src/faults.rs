//! Deliberate kernel faults for exercising the fatal-error path.
//!
//! Compiled to a no-op unless a `fault-test-*` Cargo feature is enabled; only
//! `cargo xtask smoke --fault ...` builds the kernel that way. The faults let
//! the automated tests verify that exception diagnostics, the on-screen report
//! and the guard pages really work, rather than assuming they do.

/// Triggers the configured fault, if any. Called once, shortly after the
/// first frame has been presented.
pub fn trigger() {
    #[cfg(feature = "fault-test-pagefault")]
    {
        crate::log::warn!("fault-test", "dereferencing a null pointer on purpose");
        // SAFETY: not safe at all — the point is to take a page fault on an
        // unmapped address so the handler can be observed.
        unsafe { core::ptr::read_volatile(0x10 as *const u64) };
    }
    #[cfg(feature = "fault-test-stack-overflow")]
    {
        crate::log::warn!("fault-test", "recursing until the kernel stack overflows on purpose");
        recurse(0);
    }
    #[cfg(feature = "fault-test-oom")]
    {
        crate::log::warn!("fault-test", "allocating until the machine runs out of memory on purpose");
        // Keep every block alive so memory really runs out; the allocator then
        // returns null and `alloc` calls `handle_alloc_error`, which panics.
        let mut hold = alloc::vec::Vec::new();
        loop {
            hold.push(alloc::vec![0u8; 1 << 20]);
        }
    }
}

/// Burns stack with an unbounded recursion the optimiser cannot flatten.
#[cfg(feature = "fault-test-stack-overflow")]
#[inline(never)]
#[allow(unconditional_recursion)]
fn recurse(depth: usize) -> usize {
    let mut pad = [0u8; 2048];
    pad[depth % 2048] = depth as u8;
    core::hint::black_box(&mut pad);
    recurse(depth + 1) + usize::from(pad[0])
}
