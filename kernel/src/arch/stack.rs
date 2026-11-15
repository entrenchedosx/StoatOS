//! Statically allocated kernel stacks with guard pages.
//!
//! Each stack is preceded by one page that the paging code leaves *unmapped*.
//! Running off the end of a stack therefore faults immediately instead of
//! silently corrupting whatever sits below it in memory.

use core::cell::UnsafeCell;

/// Size of a guard region (one page).
pub const GUARD_SIZE: usize = 4096;

/// A stack of `N` bytes plus its guard page, page aligned.
#[repr(C, align(4096))]
pub struct KernelStack<const N: usize> {
    guard: UnsafeCell<[u8; GUARD_SIZE]>,
    memory: UnsafeCell<[u8; N]>,
}

// SAFETY: the memory is only ever used as a hardware stack by one CPU context
// at a time; Rust code never forms references into it.
unsafe impl<const N: usize> Sync for KernelStack<N> {}

impl<const N: usize> KernelStack<N> {
    /// Total bytes occupied, guard page included.
    pub const TOTAL: usize = GUARD_SIZE + N;

    /// Creates a zeroed stack (lands in `.bss`).
    pub const fn new() -> Self {
        Self { guard: UnsafeCell::new([0; GUARD_SIZE]), memory: UnsafeCell::new([0; N]) }
    }

    /// Virtual address of the guard page.
    pub fn guard_base(&self) -> u64 {
        self.guard.get() as u64
    }

    /// Lowest usable stack address.
    pub fn bottom(&self) -> u64 {
        self.memory.get() as u64
    }

    /// Initial stack pointer (one past the highest byte), 16-byte aligned.
    pub fn top(&self) -> u64 {
        self.bottom() + N as u64
    }
}

impl<const N: usize> Default for KernelStack<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// Kernel-thread stacks owned by the scheduler, each with a guard page. They
/// live in `.bss`, so the on-disk kernel image does not grow. Slot 0 is the
/// filesystem worker; the others are the general kernel-thread pool.
pub const THREAD_STACK_COUNT: usize = 6;
pub const THREAD_STACK_BYTES: usize = 64 * 1024;

static THREAD_STACKS: [KernelStack<THREAD_STACK_BYTES>; THREAD_STACK_COUNT] = [const { KernelStack::new() }; THREAD_STACK_COUNT];

/// One stack from the kernel-thread pool.
pub fn thread_stack(index: usize) -> Option<&'static KernelStack<THREAD_STACK_BYTES>> {
    THREAD_STACKS.get(index)
}

/// Maximum number of statically registered guard pages.
pub const MAX_GUARDS: usize = 64;

/// Collects the guard-page addresses of all static kernel stacks.
///
/// The paging code skips these pages when mapping the kernel image.
pub fn static_guard_pages() -> ([u64; MAX_GUARDS], usize) {
    let mut out = [0u64; MAX_GUARDS];
    let mut n = 0;
    out[n] = super::entry::boot_stack().guard_base();
    n += 1;
    for cpu in 0..super::smp::MAX_CPUS {
        for guard in [
            super::smp::ap_stack_top_guard(cpu),
            super::gdt::double_fault_stack(cpu).guard_base(),
            super::gdt::nmi_stack(cpu).guard_base(),
            super::gdt::machine_check_stack(cpu).guard_base(),
            super::gdt::user_entry_stack(cpu).guard_base(),
        ] {
            out[n] = guard;
            n += 1;
        }
    }
    for stack in &THREAD_STACKS {
        out[n] = stack.guard_base();
        n += 1;
    }
    (out, n)
}

/// Returns whether `addr` lies inside any static stack's guard page.
pub fn is_guard_page(addr: u64) -> bool {
    let (guards, n) = static_guard_pages();
    guards[..n].iter().any(|&g| addr >= g && addr < g + GUARD_SIZE as u64)
}
