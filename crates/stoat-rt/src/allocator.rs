//! Userspace allocator: reusable 1 MiB arenas for small objects and individually
//! reclaimable page allocations for large pixel buffers. One empty arena is
//! retained for reuse; additional empty arenas return their pages immediately.
//! Process exit reclaims every remaining page through address-space teardown.
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr::{self, NonNull};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use linked_list_allocator::Heap;

const PAGE: usize = 4096;
const ARENA_PAGES: usize = 256;
const SMALL_LIMIT: usize = 128 * 1024;
const ARENAS: usize = 24;
struct Arena {
    heap: Heap,
    base: usize,
}
impl Arena {
    const fn empty() -> Self {
        Self { heap: Heap::empty(), base: 0 }
    }
}
struct Allocator {
    locked: AtomicBool,
    arenas: UnsafeCell<[Arena; ARENAS]>,
}
// SAFETY: every access to the arena array is protected by locked. Sibling
// threads share this allocator, so contention yields through the kernel rather
// than spinning out a full preemption quantum.
unsafe impl Sync for Allocator {}

#[global_allocator]
static ALLOCATOR: Allocator = Allocator { locked: AtomicBool::new(false), arenas: UnsafeCell::new([const { Arena::empty() }; ARENAS]) };

/// Successful allocations in this process. The paint loop brackets each frame
/// with this counter; it is lock-free and costs one relaxed increment per
/// allocation.
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

pub fn allocation_count() -> u64 {
    ALLOCATIONS.load(Ordering::Relaxed)
}

impl Allocator {
    fn lock(&self) {
        while self.locked.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            core::hint::spin_loop();
            super::yield_now();
        }
    }
    fn unlock(&self) {
        self.locked.store(false, Ordering::Release);
    }
    fn pages(pages: usize) -> Option<usize> {
        super::call(super::number::ALLOC, pages, 0, 0, 0).ok().filter(|&address| address != 0)
    }
}

// SAFETY: arenas return disjoint aligned blocks. Large allocations keep their
// page ownership in a private header before the aligned returned allocation.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() <= SMALL_LIMIT && layout.align() <= PAGE {
            self.lock();
            // SAFETY: the lock gives exclusive access to all arena heaps.
            let arenas = unsafe { &mut *self.arenas.get() };
            for arena in arenas.iter_mut().filter(|arena| arena.base != 0) {
                if let Ok(block) = arena.heap.allocate_first_fit(layout) {
                    ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
                    self.unlock();
                    return block.as_ptr();
                }
            }
            if let Some(arena) = arenas.iter_mut().find(|arena| arena.base == 0)
                && let Some(base) = Self::pages(ARENA_PAGES)
            {
                arena.base = base;
                // SAFETY: the fresh private page range is unused and stays
                // mapped until all allocations from this arena are returned.
                unsafe {
                    arena.heap.init(base as *mut u8, ARENA_PAGES * PAGE);
                }
                let block = arena.heap.allocate_first_fit(layout).map_or(ptr::null_mut(), NonNull::as_ptr);
                if !block.is_null() {
                    ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
                }
                self.unlock();
                return block;
            }
            self.unlock();
            return ptr::null_mut();
        }
        let header = 2 * core::mem::size_of::<usize>();
        let alignment = layout.align().max(core::mem::align_of::<usize>());
        let Some(bytes) = layout.size().max(1).checked_add(header).and_then(|n| n.checked_add(alignment - 1)) else {
            return ptr::null_mut();
        };
        let Some(pages) = bytes.checked_add(PAGE - 1).map(|n| n / PAGE).filter(|&n| n <= 8192) else {
            return ptr::null_mut();
        };
        let Some(base) = Self::pages(pages) else {
            return ptr::null_mut();
        };
        let address = (base + header + alignment - 1) & !(alignment - 1);
        // SAFETY: header lies entirely inside the fresh page allocation, is
        // usize aligned and precedes the caller-owned bytes without overlap.
        unsafe {
            let p = address as *mut usize;
            p.sub(2).write(base);
            p.sub(1).write(pages);
        }
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        address as *mut u8
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        self.lock();
        // SAFETY: exclusive heap access under the allocator lock.
        let arenas = unsafe { &mut *self.arenas.get() };
        let address = pointer as usize;
        if let Some(index) = arenas.iter().position(|a| a.base != 0 && address >= a.base && address < a.base + ARENA_PAGES * PAGE) {
            // SAFETY: GlobalAlloc contract guarantees pointer/layout describe
            // the live allocation returned from this arena exactly once.
            unsafe {
                arenas[index].heap.deallocate(NonNull::new_unchecked(pointer), layout);
            }
            // A game can temporarily expand its job queues or chunk metadata
            // across many arenas. Keep one warm arena, but do not retain every
            // high-water allocation for the rest of the process lifetime.
            let release = arenas[index].heap.used() == 0
                && arenas.iter().enumerate().any(|(other, arena)| other != index && arena.base != 0 && arena.heap.used() == 0);
            let base = arenas[index].base;
            if release {
                // No live allocation points into the heap now. Replace its
                // free-list state before releasing the lock or unmapping it.
                arenas[index] = Arena::empty();
            }
            self.unlock();
            if release {
                let _ = super::call(super::number::FREE, base, ARENA_PAGES, 0, 0);
            }
            return;
        }
        self.unlock();
        // SAFETY: non-arena allocations carry the initialized private header
        // written by alloc, and the caller has relinquished the allocation.
        let (base, pages) = unsafe {
            let p = pointer.cast::<usize>();
            (p.sub(2).read(), p.sub(1).read())
        };
        let _ = super::call(super::number::FREE, base, pages, 0, 0);
    }
}
