//! Kernel heap and the global allocator.
//!
//! The heap lives in its own virtual window ([`layout::HEAP_BASE`]) backed by
//! frames mapped on demand. The free-list algorithm comes from the
//! `linked_list_allocator` crate; StoatOS wraps it with an interrupt-safe lock,
//! on-demand growth, usage statistics and failure diagnostics.
//!
//! Allocation failure returns null, which makes `alloc` call
//! `handle_alloc_error`; that panics, and the panic handler produces the
//! fatal-error screen. Interrupt handlers never allocate.

use core::alloc::{GlobalAlloc, Layout};
use core::ptr::{self, NonNull};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use linked_list_allocator::Heap;
use x86_64::VirtAddr;

use super::layout::{self, PAGE_SIZE, align_up};
use super::paging;
use crate::sync::SpinLock;

/// Extra bytes requested on top of a failing allocation when growing, to cover
/// alignment padding and the free-list hole header.
const GROWTH_SLACK: usize = 128;

/// Heap usage statistics.
#[derive(Debug, Clone, Copy)]
pub struct HeapStats {
    /// Bytes currently committed to the heap.
    pub size: u64,
    /// Bytes handed out (including allocator bookkeeping).
    pub used: u64,
    /// Highest `used` value observed.
    pub peak: u64,
    /// Successful allocations since boot.
    pub allocations: u64,
    /// Allocations that returned null.
    pub failures: u64,
}

/// The kernel's global allocator.
pub struct KernelAllocator {
    heap: SpinLock<Heap>,
    /// Bytes of the heap window currently mapped.
    committed: AtomicU64,
    peak: AtomicU64,
    allocations: AtomicU64,
    /// Successful allocations made by the desktop task while a shell-paint
    /// audit was open. Unlike `allocations`, this excludes work another task
    /// completed while the desktop was preempted mid-frame.
    desktop_allocations: AtomicU64,
    failures: AtomicU64,
}

/// Set only while the desktop is bracketing a repaint. Keeping this false at
/// rest means an ordinary allocation pays one relaxed load, not a per-CPU
/// lookup; while it is true the allocator checks which task is running.
static SHELL_AUDIT_ENABLED: AtomicBool = AtomicBool::new(false);

#[global_allocator]
static ALLOCATOR: KernelAllocator = KernelAllocator::new();

impl KernelAllocator {
    const fn new() -> Self {
        Self {
            heap: SpinLock::new("kernel-heap", Heap::empty()),
            committed: AtomicU64::new(0),
            peak: AtomicU64::new(0),
            allocations: AtomicU64::new(0),
            desktop_allocations: AtomicU64::new(0),
            failures: AtomicU64::new(0),
        }
    }

    /// Maps more memory at the end of the heap so that at least `needed` more
    /// bytes become available. Returns whether the heap grew.
    fn grow(&self, heap: &mut Heap, needed: usize) -> bool {
        let committed = self.committed.load(Ordering::Relaxed);
        let wanted = align_up((needed as u64).max(layout::HEAP_GROWTH_STEP), PAGE_SIZE);
        let remaining = layout::HEAP_MAX_SIZE - committed;
        let grow_by = wanted.min(remaining);
        if grow_by < align_up(needed as u64, PAGE_SIZE) {
            return false; // hit the reserved window limit
        }
        let start = VirtAddr::new(layout::HEAP_BASE + committed);
        if paging::map_new_pages(start, grow_by / PAGE_SIZE, paging::kernel_data_flags()).is_err() {
            return false;
        }
        // SAFETY: the new range directly follows the heap's current end and was
        // just mapped read/write.
        unsafe { heap.extend(grow_by as usize) };
        self.committed.store(committed + grow_by, Ordering::Relaxed);
        true
    }
}

// SAFETY: `alloc` returns either null or a block satisfying `layout` that no
// one else owns (guaranteed by the free-list allocator); `dealloc` only receives
// blocks previously returned by `alloc` with the same layout (GlobalAlloc contract).
unsafe impl GlobalAlloc for KernelAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut heap = self.heap.lock();
        let mut result = heap.allocate_first_fit(layout);
        if result.is_err() && self.grow(&mut heap, layout.size() + layout.align() + GROWTH_SLACK) {
            result = heap.allocate_first_fit(layout);
        }
        match result {
            Ok(block) => {
                self.allocations.fetch_add(1, Ordering::Relaxed);
                if SHELL_AUDIT_ENABLED.load(Ordering::Relaxed) && crate::process::desktop_task_active() {
                    self.desktop_allocations.fetch_add(1, Ordering::Relaxed);
                }
                self.peak.fetch_max(heap.used() as u64, Ordering::Relaxed);
                block.as_ptr()
            }
            Err(()) => {
                self.failures.fetch_add(1, Ordering::Relaxed);
                crate::log::error!(
                    "heap",
                    "allocation of {} bytes (align {}) failed: heap {} KiB, used {} KiB, free frames {}",
                    layout.size(),
                    layout.align(),
                    heap.size() / 1024,
                    heap.used() / 1024,
                    super::frames::stats().free_frames
                );
                ptr::null_mut()
            }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let Some(block) = NonNull::new(ptr) else { return };
        let mut heap = self.heap.lock();
        // SAFETY: per the GlobalAlloc contract `ptr` was allocated here with `layout`.
        unsafe { heap.deallocate(block, layout) };
    }
}

/// Maps the initial heap and enables `alloc`.
pub fn init() {
    let initial = layout::HEAP_INITIAL_SIZE;
    paging::map_new_pages(VirtAddr::new(layout::HEAP_BASE), initial / PAGE_SIZE, paging::kernel_data_flags())
        .expect("out of memory mapping the initial kernel heap");
    // SAFETY: the range was just mapped read/write and is used for nothing else.
    unsafe { ALLOCATOR.heap.lock().init(layout::HEAP_BASE as *mut u8, initial as usize) };
    ALLOCATOR.committed.store(initial, Ordering::Relaxed);
    crate::log::info!("heap", "kernel heap online: {} MiB at {:#x}", initial / (1024 * 1024), layout::HEAP_BASE);
}

/// Successful allocations since boot, read without taking the heap lock so a
/// paint-budget audit can bracket a hot path cheaply.
pub fn allocations() -> u64 {
    ALLOCATOR.allocations.load(Ordering::Relaxed)
}

/// Successful allocations made by the desktop task while a shell audit is
/// open. Read without the heap lock, like [`allocations`].
pub fn desktop_allocations() -> u64 {
    ALLOCATOR.desktop_allocations.load(Ordering::Relaxed)
}

/// Opens a window in which allocations are also attributed to the desktop task.
pub fn begin_shell_allocation_audit() {
    SHELL_AUDIT_ENABLED.store(true, Ordering::Relaxed);
}

/// Closes the window opened by [`begin_shell_allocation_audit`].
pub fn end_shell_allocation_audit() {
    SHELL_AUDIT_ENABLED.store(false, Ordering::Relaxed);
}

/// Current heap statistics.
pub fn stats() -> HeapStats {
    let heap = ALLOCATOR.heap.lock();
    HeapStats {
        size: heap.size() as u64,
        used: heap.used() as u64,
        peak: ALLOCATOR.peak.load(Ordering::Relaxed),
        allocations: ALLOCATOR.allocations.load(Ordering::Relaxed),
        failures: ALLOCATOR.failures.load(Ordering::Relaxed),
    }
}
