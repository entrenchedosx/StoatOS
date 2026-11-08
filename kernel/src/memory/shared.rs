//! Reference-counted physical page runs shared between the kernel and user
//! address spaces (graphical surfaces).
//!
//! Every run is one physically contiguous block of zeroed frames, so the kernel
//! reaches it through the direct map as one slice and a user mapping is a plain
//! list of PTEs. A run lives in a fixed-size table: creating, retaining and
//! releasing one never allocates, so none of these can reach the kernel's
//! allocation-failure handler, and they are safe to call with the scheduler lock
//! held. The run is freed when the last holder releases it.
//!
//! Holders: the object that created it (the window server's surface) holds one
//! reference, and each user mapping of it holds one more. A destroyed surface
//! therefore stays valid memory for a client that has not yet unmapped it, and
//! its frames return to the allocator only after the last mapping is gone: a
//! client can never touch a frame that has been given to someone else.

use core::sync::atomic::{AtomicU64, Ordering};

use x86_64::PhysAddr;
use x86_64::structures::paging::PhysFrame;

use super::{frames, phys_to_virt};
use crate::sync::SpinLock;

/// Runs that can exist at once (a surface owns one each).
pub const MAX_RUNS: usize = 16;
const PAGE: usize = 4096;

/// Names one run. The generation makes a stale name harmless after the slot is reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunId {
    slot: u8,
    generation: u32,
}

#[derive(Clone, Copy)]
struct Slot {
    generation: u32,
    refs: u32,
    base: u64,
    pages: usize,
}

const EMPTY: Slot = Slot { generation: 0, refs: 0, base: 0, pages: 0 };

static TABLE: SpinLock<[Slot; MAX_RUNS]> = SpinLock::new("shared-frames", [EMPTY; MAX_RUNS]);
static LIVE_FRAMES: AtomicU64 = AtomicU64::new(0);
static PEAK_FRAMES: AtomicU64 = AtomicU64::new(0);
static CREATED: AtomicU64 = AtomicU64::new(0);
static FREED: AtomicU64 = AtomicU64::new(0);

/// Allocates `pages` zeroed contiguous frames with one reference (the caller's).
/// Fails when no contiguous run of that size exists or the table is full.
pub fn create(pages: usize) -> Option<RunId> {
    if pages == 0 {
        return None;
    }
    // Reserve the slot before allocating, so a full table fails cheaply.
    let slot = TABLE.lock().iter().position(|s| s.refs == 0)?;
    let first = frames::alloc_contiguous(pages, 1)?;
    let base = first.start_address().as_u64();
    // A fresh run must never expose what the frames held before. Clearing them
    // is the most expensive part of creating a full-screen surface, so it runs
    // with no lock held: the id does not exist yet, so nothing can reach these
    // frames, and the table lock does not cover a multi-megabyte zeroing pass.
    // SAFETY: the frames were just allocated, so nothing else references them.
    unsafe { core::ptr::write_bytes(phys_to_virt(PhysAddr::new(base)).as_mut_ptr::<u8>(), 0, pages * PAGE) };
    let mut table = TABLE.lock();
    // Only one task runs at a time and creation is not reentrant, so the slot is
    // still free. Check anyway: on several cores it must free, not alias.
    if table[slot].refs != 0 {
        drop(table);
        for page in 0..pages {
            // SAFETY: these frames are still private to this call.
            unsafe { frames::free(PhysFrame::containing_address(PhysAddr::new(base + (page * PAGE) as u64))) };
        }
        return None;
    }
    let generation = table[slot].generation.wrapping_add(1);
    table[slot] = Slot { generation, refs: 1, base, pages };
    drop(table);
    let live = LIVE_FRAMES.fetch_add(pages as u64, Ordering::Relaxed) + pages as u64;
    PEAK_FRAMES.fetch_max(live, Ordering::Relaxed);
    CREATED.fetch_add(1, Ordering::Relaxed);
    Some(RunId { slot: slot as u8, generation })
}

fn live(table: &mut [Slot; MAX_RUNS], id: RunId) -> Option<&mut Slot> {
    let slot = table.get_mut(usize::from(id.slot))?;
    (slot.refs != 0 && slot.generation == id.generation).then_some(slot)
}

/// Adds a reference. Returns false if the run no longer exists.
pub fn retain(id: RunId) -> bool {
    let mut table = TABLE.lock();
    match live(&mut table, id) {
        Some(slot) => {
            slot.refs += 1;
            true
        }
        None => false,
    }
}

/// Drops a reference; the frames are freed with the last one.
///
/// The run is detached from the table under its lock, but the frames are given
/// back *after* that lock is released. A full-screen surface can be several
/// thousand frames, and returning them one at a time while holding the table
/// lock kept interrupts off for the whole teardown. Detaching first is safe:
/// the slot is already empty, so no other holder can retain or map the run, and
/// the frames cannot be handed to anyone else until they are freed.
pub fn release(id: RunId) {
    let Some((base, pages)) = detach(id) else { return };
    for page in 0..pages {
        // SAFETY: the last reference is gone, so no mapping or kernel view of
        // these frames remains, and each frame is returned exactly once.
        unsafe { frames::free(PhysFrame::containing_address(PhysAddr::new(base + (page * PAGE) as u64))) };
    }
    LIVE_FRAMES.fetch_sub(pages as u64, Ordering::Relaxed);
    FREED.fetch_add(1, Ordering::Relaxed);
}

/// Drops one reference under the table lock and returns the frames that must be
/// given back, if this was the last one.
fn detach(id: RunId) -> Option<(u64, usize)> {
    let mut table = TABLE.lock();
    let slot = live(&mut table, id)?;
    slot.refs -= 1;
    if slot.refs != 0 {
        return None;
    }
    let run = (slot.base, slot.pages);
    slot.base = 0;
    slot.pages = 0;
    Some(run)
}

/// Physical base address and size in pages, if the run exists.
pub fn extent(id: RunId) -> Option<(u64, usize)> {
    let mut table = TABLE.lock();
    live(&mut table, id).map(|slot| (slot.base, slot.pages))
}

/// The run as pixels. The caller must hold a reference for as long as it uses the slice.
///
/// # Safety
/// The returned slice aliases memory a client may write concurrently; callers
/// treat its contents as untrusted bytes and never rely on them for safety.
pub unsafe fn pixels<'a>(id: RunId) -> Option<&'a [u32]> {
    let (base, pages) = extent(id)?;
    // SAFETY: the run is physically contiguous and mapped by the direct map;
    // the caller's reference keeps the frames allocated.
    Some(unsafe { core::slice::from_raw_parts(phys_to_virt(PhysAddr::new(base)).as_ptr::<u32>(), pages * PAGE / 4) })
}

/// The run as mutable pixels. Same contract as [`pixels`].
///
/// # Safety
/// As [`pixels`]; additionally the caller must not create overlapping mutable views.
pub unsafe fn pixels_mut<'a>(id: RunId) -> Option<&'a mut [u32]> {
    let (base, pages) = extent(id)?;
    // SAFETY: as in `pixels`; exclusivity is the caller's obligation.
    Some(unsafe { core::slice::from_raw_parts_mut(phys_to_virt(PhysAddr::new(base)).as_mut_ptr::<u32>(), pages * PAGE / 4) })
}

/// Frames held by shared runs right now.
pub fn live_frames() -> u64 {
    LIVE_FRAMES.load(Ordering::Relaxed)
}

/// `(live runs, live frames, peak frames, runs created, runs freed)`.
pub fn stats() -> (usize, u64, u64, u64, u64) {
    let live_runs = TABLE.lock().iter().filter(|s| s.refs != 0).count();
    (live_runs, live_frames(), PEAK_FRAMES.load(Ordering::Relaxed), CREATED.load(Ordering::Relaxed), FREED.load(Ordering::Relaxed))
}
