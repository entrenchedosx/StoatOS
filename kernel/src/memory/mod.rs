//! Memory management: physical frames, the kernel's own page tables, the heap.
//!
//! Boot order matters and is encoded in [`init`]:
//!   1. [`frames`] turns the bootloader memory map into a frame allocator.
//!   2. [`paging`] builds StoatOS's own page tables (W^X kernel image, direct
//!      map of RAM, write-combined framebuffer, guard pages) and switches to them.
//!   3. [`heap`] maps the kernel heap and enables `alloc`.

pub mod frames;
pub mod heap;
pub mod layout;
pub mod page_cache;
pub mod paging;
pub mod selftest;
pub mod shared;
pub mod shm;
pub mod user;

use core::sync::atomic::{AtomicU64, Ordering};

use x86_64::{PhysAddr, VirtAddr};

use crate::boot::BootInfo;

static HHDM_OFFSET: AtomicU64 = AtomicU64::new(0);

/// Offset of the higher-half direct map (all RAM is mapped at `phys + offset`).
/// Zero until [`set_hhdm_offset`] runs.
pub fn hhdm_offset() -> u64 {
    HHDM_OFFSET.load(Ordering::Relaxed)
}

/// Records where the bootloader mapped physical memory. Called immediately
/// after boot-info validation so even early fault diagnostics can walk page
/// tables.
pub fn set_hhdm_offset(offset: u64) {
    HHDM_OFFSET.store(offset, Ordering::Relaxed);
}

/// Translates a physical address into its direct-map virtual address.
pub fn phys_to_virt(phys: PhysAddr) -> VirtAddr {
    VirtAddr::new(hhdm_offset() + phys.as_u64())
}

/// Aggregate memory statistics for the UI and terminal.
#[derive(Debug, Clone, Copy)]
pub struct MemoryStats {
    /// Bytes of RAM the bootloader reported as usable.
    pub usable_bytes: u64,
    pub total_frames: u64,
    pub free_frames: u64,
    pub heap_size: u64,
    pub heap_used: u64,
    pub heap_peak: u64,
    pub heap_allocs: u64,
    pub heap_failures: u64,
}

impl MemoryStats {
    pub fn used_bytes(&self) -> u64 {
        (self.total_frames - self.free_frames) * layout::PAGE_SIZE
    }
}

/// Snapshot of current memory usage.
pub fn stats() -> MemoryStats {
    let f = frames::stats();
    let h = heap::stats();
    MemoryStats {
        usable_bytes: f.usable_bytes,
        total_frames: f.total_frames,
        free_frames: f.free_frames,
        heap_size: h.size,
        heap_used: h.used,
        heap_peak: h.peak,
        heap_allocs: h.allocations,
        heap_failures: h.failures,
    }
}

/// Initialises all memory management. Must be called once, early, with
/// interrupts disabled and after the IDT is loaded (so faults are diagnosable).
/// Returns the bootloader's own allocations (its heap, page tables, the memory
/// map and responses, the files it read from the boot disk) to the frame
/// allocator. Call only after everything copied what it needs from the
/// bootloader's responses and no code can still reach that memory. Returns the
/// bytes released.
pub fn reclaim_bootloader_memory(boot: &BootInfo) -> u64 {
    let mut bytes = 0;
    for region in boot.memory_map.regions().iter().filter(|r| r.kind == crate::boot::RegionKind::BootloaderReclaimable) {
        // SAFETY: the kernel runs on its own page tables, stacks, GDT and IDT and
        // copied every bootloader response it needs into `BootInfo`; the
        // direct map already covers these frames for the allocator's use.
        bytes += unsafe { frames::reclaim(region.base, region.length) };
    }
    bytes
}

pub fn init(boot: &'static BootInfo) {
    set_hhdm_offset(boot.hhdm_offset);
    layout::check_against_hhdm(boot.hhdm_offset);
    frames::init(boot);
    paging::init(boot);
    heap::init();
}
