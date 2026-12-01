//! Physical frame allocator.
//!
//! A bitmap (see [`stoat_util::bitmap::FrameBitmap`]) tracks every 4 KiB frame
//! up to the highest usable address. Only memory the bootloader marked *usable*
//! is ever handed out; the kernel image, modules, ACPI tables, framebuffer and
//! bootloader structures are never touched. The first MiB is withheld as well
//! (legacy structures, real-mode trampolines, DMA-friendly low memory).

use stoat_util::bitmap::{FrameBitmap, FreeError};
use x86_64::PhysAddr;
use x86_64::structures::paging::{FrameAllocator, PhysFrame, Size4KiB};

use super::layout::{PAGE_SIZE, align_down, align_up};
use super::phys_to_virt;
use crate::boot::{BootInfo, RegionKind};
use crate::sync::{Once, SpinLock};

/// Frames below this number (the first MiB) are never allocated.
const FIRST_ALLOCATABLE_FRAME: usize = 256;

static ALLOCATOR: Once<SpinLock<FrameBitmap<'static>>> = Once::new();
static USABLE_BYTES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Frames freed while secondary CPUs are online are held here until a
/// cross-CPU TLB shootdown has been acknowledged. A CPU can otherwise retain a
/// stale translation to a frame that has already been handed to a new owner.
/// The ring is fixed-size so the free path never allocates; if it fills, the
/// frame is leaked rather than reused unsafely.
const DEFERRED_FRAMES: usize = 16 * 1024;

struct DeferredFrames {
    frames: [Option<PhysFrame<Size4KiB>>; DEFERRED_FRAMES],
    sequence: [u64; DEFERRED_FRAMES],
    len: usize,
    dropped: u64,
}

impl DeferredFrames {
    const fn new() -> Self {
        Self { frames: [None; DEFERRED_FRAMES], sequence: [0; DEFERRED_FRAMES], len: 0, dropped: 0 }
    }
}

static DEFERRED: SpinLock<DeferredFrames> = SpinLock::new("frame-deferred", DeferredFrames::new());
static DEFERRED_DROPPED_REPORTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Frame allocator statistics.
#[derive(Debug, Clone, Copy)]
pub struct FrameStats {
    pub usable_bytes: u64,
    pub total_frames: u64,
    pub free_frames: u64,
    /// Fewest free frames ever observed after an allocation (peak demand).
    pub min_free_frames: u64,
}

/// Lowest free-frame count seen right after an allocation. Updated under the
/// allocator lock, read without it.
static MIN_FREE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(u64::MAX);

fn note_free_count(free: usize) {
    MIN_FREE.fetch_min(free as u64, core::sync::atomic::Ordering::Relaxed);
}

/// Builds the allocator from the boot memory map.
///
/// # Panics
/// Panics if the machine has no usable memory or no region is large enough to
/// hold the bitmap itself.
pub fn init(boot: &BootInfo) {
    let regions = boot.memory_map.regions();
    // The map is the first thing to read when a small-RAM boot misbehaves:
    // Limine fails to load a module that needs more contiguous memory than
    // any one region offers (see docs/BOOT_MEMORY.md).
    for r in regions {
        crate::log::debug!("memory", "map {:#011x}-{:#011x} {:>8} KiB {}", r.base, r.end(), r.length / 1024, r.kind.name());
    }
    let top = regions.iter().filter(|r| r.kind == RegionKind::Usable).map(|r| r.end()).max().expect("firmware reported no usable memory");
    let frames = (top / PAGE_SIZE) as usize;
    let words = FrameBitmap::words_needed(frames);
    let bitmap_bytes = align_up(words as u64 * 8, PAGE_SIZE);

    // Find a home for the bitmap: the first usable region (above 1 MiB) that
    // can hold it.
    let min_base = FIRST_ALLOCATABLE_FRAME as u64 * PAGE_SIZE;
    let bitmap_phys = regions
        .iter()
        .filter(|r| r.kind == RegionKind::Usable)
        .find_map(|r| {
            let start = align_up(r.base.max(min_base), PAGE_SIZE);
            (r.end() >= start + bitmap_bytes).then_some(start)
        })
        .expect("no usable region large enough for the frame bitmap");

    // SAFETY: the bitmap region is usable RAM mapped by the HHDM, not used by
    // anything else, and is reserved below for the allocator's whole lifetime.
    let storage: &'static mut [u64] =
        unsafe { core::slice::from_raw_parts_mut(phys_to_virt(PhysAddr::new(bitmap_phys)).as_mut_ptr::<u64>(), words) };
    let mut bitmap = FrameBitmap::new(storage, frames);

    let mut usable_bytes = 0;
    for region in regions.iter().filter(|r| r.kind == RegionKind::Usable) {
        usable_bytes += region.length;
        let first = (align_up(region.base, PAGE_SIZE) / PAGE_SIZE) as usize;
        let last = (align_down(region.end(), PAGE_SIZE) / PAGE_SIZE) as usize;
        if last > first {
            bitmap.mark_free_range(first, last - first);
        }
    }
    // Withdraw the first MiB, then the bitmap's own pages.
    bitmap.mark_used_range(0, FIRST_ALLOCATABLE_FRAME);
    bitmap.mark_used_range((bitmap_phys / PAGE_SIZE) as usize, (bitmap_bytes / PAGE_SIZE) as usize);

    USABLE_BYTES.store(usable_bytes, core::sync::atomic::Ordering::Relaxed);
    crate::log::info!(
        "frames",
        "{} MiB usable RAM, {} frames tracked, {} free ({} MiB); bitmap {} KiB at {:#x}",
        usable_bytes / (1024 * 1024),
        frames,
        bitmap.free_count(),
        bitmap.free_count() as u64 * PAGE_SIZE / (1024 * 1024),
        bitmap_bytes / 1024,
        bitmap_phys
    );
    assert!(ALLOCATOR.set(SpinLock::new("frame-allocator", bitmap)).is_ok(), "frames initialised twice");
}

fn allocator() -> &'static SpinLock<FrameBitmap<'static>> {
    ALLOCATOR.expect("frame allocator")
}

fn frame_at(index: usize) -> PhysFrame<Size4KiB> {
    PhysFrame::containing_address(PhysAddr::new(index as u64 * PAGE_SIZE))
}

/// Allocates one frame. Its contents are unspecified.
pub fn alloc() -> Option<PhysFrame<Size4KiB>> {
    let mut a = allocator().lock();
    let frame = a.alloc().map(frame_at);
    note_free_count(a.free_count());
    frame
}

/// Frames kept back from user address spaces. The kernel heap grows by taking
/// frames, so a process that took every last one would make the next kernel
/// allocation (a system call buffer, a log record) fatal. User mappings fail
/// with an ordinary out-of-memory error while this many frames remain.
pub const USER_RESERVE_FRAMES: usize = 512;

/// Allocates one zeroed frame for a user address space, refusing to dip into
/// the kernel's reserve.
pub fn alloc_user_zeroed() -> Option<PhysFrame<Size4KiB>> {
    let frame = {
        let mut a = allocator().lock();
        if a.free_count() <= USER_RESERVE_FRAMES {
            return None;
        }
        let frame = a.alloc().map(frame_at);
        note_free_count(a.free_count());
        frame
    }?;
    // SAFETY: the frame was just allocated, so nothing else references it; it
    // lies in usable RAM covered by the direct map.
    unsafe {
        core::ptr::write_bytes(phys_to_virt(frame.start_address()).as_mut_ptr::<u8>(), 0, PAGE_SIZE as usize);
    }
    Some(frame)
}

/// Allocates one frame and zero-fills it.
pub fn alloc_zeroed() -> Option<PhysFrame<Size4KiB>> {
    let frame = alloc()?;
    // SAFETY: the frame was just allocated, so nothing else references it; it
    // lies in usable RAM covered by the direct map.
    unsafe {
        core::ptr::write_bytes(phys_to_virt(frame.start_address()).as_mut_ptr::<u8>(), 0, PAGE_SIZE as usize);
    }
    Some(frame)
}

/// Allocates `count` physically contiguous frames aligned to `align_frames`
/// (a power of two, in frames).
pub fn alloc_contiguous(count: usize, align_frames: usize) -> Option<PhysFrame<Size4KiB>> {
    let mut a = allocator().lock();
    let frame = a.alloc_contiguous(count, align_frames).map(frame_at);
    note_free_count(a.free_count());
    frame
}

/// Returns a frame to the allocator.
///
/// # Safety
/// The caller must own `frame` (it came from this allocator), and no mapping or
/// pointer may use it afterwards.
pub unsafe fn free(frame: PhysFrame<Size4KiB>) {
    if crate::process::smp_reclaim_deferred() {
        let mut deferred = DEFERRED.lock();
        if deferred.len == DEFERRED_FRAMES {
            deferred.dropped += 1;
            if !DEFERRED_DROPPED_REPORTED.swap(true, core::sync::atomic::Ordering::Relaxed) {
                crate::log::error!("frames", "deferred frame ring full; leaking frames until the next TLB drain");
            }
            return;
        }
        let index = deferred.len;
        deferred.frames[index] = Some(frame);
        deferred.sequence[index] = crate::arch::smp::tlb_epoch();
        deferred.len += 1;
        return;
    }
    // SAFETY: the caller transferred ownership of `frame`.
    unsafe { free_now(frame) }
}

/// Frees a frame immediately. Only called with ownership of the frame and,
/// while APs are online, only from the deferred drain after a TLB barrier.
unsafe fn free_now(frame: PhysFrame<Size4KiB>) {
    let index = (frame.start_address().as_u64() / PAGE_SIZE) as usize;
    match allocator().lock().free_frame(index) {
        Ok(()) => {}
        Err(FreeError::AlreadyFree) => {
            crate::log::error!("frames", "double free of frame {:#x}", frame.start_address());
        }
        Err(FreeError::OutOfRange) => {
            crate::log::error!("frames", "free of out-of-range frame {:#x}", frame.start_address());
        }
    }
}

/// True when a frame is waiting for a cross-CPU TLB barrier.
pub fn deferred_pending() -> bool {
    DEFERRED.lock().len != 0
}

/// Invalidates other CPUs and releases frames queued before that shootdown.
/// Called from the BSP timer, outside every scheduler/address-space lock. If an
/// AP does not acknowledge, the frames stay queued for the next attempt.
pub fn reclaim_deferred() {
    let dirty = crate::arch::smp::take_tlb_dirty();
    let pending = deferred_pending();
    if !dirty && !pending {
        return;
    }
    let online = crate::arch::smp::online_count() as usize;
    if online <= 1 {
        drain(u64::MAX);
        return;
    }
    let (acknowledged, sequence) = crate::arch::smp::shootdown_epoch(0);
    if acknowledged + 1 < online {
        // Leave both the dirty bit and the frames queued for the next tick; an
        // unresponsive CPU must not turn into unsafe frame reuse.
        crate::arch::smp::mark_tlb_dirty();
        return;
    }
    // `sequence` is the barrier this call completed, not the global current
    // epoch. A concurrent publisher can advance the global epoch before its
    // remote flushes finish; draining against that newer value would release
    // frames whose stale translations still exist on another CPU.
    drain(sequence);
}

fn drain(cutoff: u64) {
    let mut deferred = DEFERRED.lock();
    let mut index = 0;
    while index < deferred.len {
        if deferred.sequence[index] >= cutoff {
            index += 1;
            continue;
        }
        let frame = deferred.frames[index].take().expect("deferred frame");
        deferred.len -= 1;
        let last = deferred.len;
        let moved = deferred.frames[last].take();
        deferred.frames[index] = moved;
        deferred.sequence[index] = deferred.sequence[last];
        // SAFETY: the frame was queued by `free` and a TLB barrier covering it
        // has been acknowledged by every online CPU.
        unsafe { free_now(frame) }
    }
}

/// Adds the whole pages inside `[base, base + length)` to the free pool. For
/// memory that was withheld at boot (the bootloader's own allocations) once
/// nothing refers to it any more. Returns the bytes released.
///
/// # Safety
/// No pointer, mapping or DMA agent may use the range afterwards, and it must
/// not overlap memory the allocator already tracks as free.
pub unsafe fn reclaim(base: u64, length: u64) -> u64 {
    let first = (align_up(base, PAGE_SIZE) / PAGE_SIZE) as usize;
    let last = (align_down(base.saturating_add(length), PAGE_SIZE) / PAGE_SIZE) as usize;
    if last <= first {
        return 0;
    }
    let mut a = allocator().lock();
    // The allocator tracks memory only up to the highest usable address, so
    // bootloader memory above that (top of RAM on larger machines) cannot be
    // added to the pool; it is simply left alone.
    let tracked = a.total_frames();
    if first >= tracked {
        return 0;
    }
    let last = last.min(tracked);
    match a.free_frames(first, last - first) {
        Ok(()) => (last - first) as u64 * PAGE_SIZE,
        Err(error) => {
            crate::log::error!("frames", "cannot reclaim {base:#x}+{length:#x}: {error:?}");
            0
        }
    }
}

/// Frames currently waiting for a TLB barrier (diagnostics).
pub fn deferred_count() -> usize {
    DEFERRED.lock().len
}

/// Current allocator statistics.
pub fn stats() -> FrameStats {
    let a = allocator().lock();
    FrameStats {
        usable_bytes: USABLE_BYTES.load(core::sync::atomic::Ordering::Relaxed),
        total_frames: a.total_frames() as u64,
        free_frames: a.free_count() as u64,
        min_free_frames: MIN_FREE.load(core::sync::atomic::Ordering::Relaxed).min(a.free_count() as u64),
    }
}

/// Adapter that lets the page-table mapper obtain zeroed frames for new tables.
pub struct TableFrameAllocator;

// SAFETY: `allocate_frame` returns frames exclusively owned by the caller
// (unused, 4 KiB aligned).
unsafe impl FrameAllocator<Size4KiB> for TableFrameAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame<Size4KiB>> {
        alloc_zeroed()
    }
}
