//! Named POSIX-style shared-memory objects.
//!
//! An object is a bounded, sparse array of physical frames. A process reserves
//! virtual address space for a mapping and the first access to a page commits
//! the object's frame, so two processes that map the same offset see the same
//! physical page after the first touch. Frames belong to the object, not to any
//! address space: unmapping one process never frees memory another process can
//! still reach.
//!
//! Lifetime is reference counted. Every descriptor from `SHM_OPEN` holds one
//! reference and every mapping holds another. `SHM_UNLINK` only removes the
//! name; an unlinked object whose last holder goes away is freed. A named
//! object with no holders stays in the table until it is unlinked, exactly like
//! a POSIX shared-memory name.
//!
//! `SHM_TRUNCATE` may grow an object while it is mapped. Shrinking is refused
//! while mappings exist: a mapping records its page range at creation time and
//! freeing frames underneath it would leave dangling PTEs, so the operation
//! fails with `EBUSY` instead of corrupting a process.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use x86_64::structures::paging::{PhysFrame, Size4KiB};

use super::frames;
use crate::sync::SpinLock;

/// Objects that may exist at once (named or still referenced after unlink).
pub const MAX_OBJECTS: usize = 16;
/// Largest object, in bytes. The frame metadata is allocated up front even
/// though the data frames are lazy, so the bound keeps that table small too.
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;
/// Longest name, including the leading slash.
pub const MAX_NAME: usize = 64;
const PAGE: u64 = 4096;

/// A stable reference to an object. The generation makes a stale id harmless
/// after its slot has been reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShmId {
    slot: u16,
    generation: u32,
}

impl ShmId {
    /// Packs the id for transport through the descriptor table, which must not
    /// depend on the kernel's memory module.
    pub fn to_raw(self) -> u64 {
        (u64::from(self.generation) << 16) | u64::from(self.slot)
    }

    pub fn from_raw(raw: u64) -> Option<Self> {
        let slot = (raw & 0xffff) as u16;
        let generation = (raw >> 16) as u32;
        (generation != 0 && usize::from(slot) < MAX_OBJECTS).then_some(Self { slot, generation })
    }
}

struct Object {
    name: String,
    /// Sandbox root of the creating process; `None` for a trusted creator.
    /// The global name space is not a way around the sandbox path policy: a
    /// restricted process may only reach names created under its own root.
    owner: Option<String>,
    /// One entry per page of `size`; `None` until the page is first touched.
    pages: Vec<Option<PhysFrame<Size4KiB>>>,
    size: u64,
    /// Descriptors plus mappings. The name itself is not a reference.
    refs: u32,
    /// Mappings that must not be freed underneath by a shrink.
    mappings: u32,
    unlinked: bool,
    generation: u32,
}

static TABLE: SpinLock<Vec<Object>> = SpinLock::new("shared-memory", Vec::new());
static LIVE_BYTES: AtomicU64 = AtomicU64::new(0);
static PEAK_BYTES: AtomicU64 = AtomicU64::new(0);
static CREATED: AtomicU64 = AtomicU64::new(0);

/// Whether `name` may be used for an object: one leading slash, at least one
/// more character, no other slash and no control characters.
pub fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() >= 2
        && bytes.len() <= MAX_NAME
        && bytes[0] == b'/'
        && !bytes[1..].contains(&b'/')
        && !bytes.iter().any(|byte| byte.is_ascii_control())
}

fn page_count(size: u64) -> usize {
    size.div_ceil(PAGE) as usize
}

/// A page table of `count` untouched entries, or `None` when the metadata
/// itself cannot be allocated. `vec![None; n]` aborts the kernel on allocation
/// failure, which a userspace size request must never be able to trigger.
fn page_table(count: usize) -> Option<Vec<Option<PhysFrame<Size4KiB>>>> {
    let mut pages = Vec::new();
    pages.try_reserve_exact(count).ok()?;
    pages.resize(count, None);
    Some(pages)
}

fn find(table: &[Object], name: &str) -> Option<usize> {
    table.iter().position(|object| !object.unlinked && object.name == name)
}

fn live(table: &[Object], id: ShmId) -> Option<usize> {
    let index = usize::from(id.slot);
    let object = table.get(index)?;
    (object.refs != 0 && object.generation == id.generation).then_some(index)
}

fn free_frames(object: &mut Object) {
    for frame in object.pages.drain(..).flatten() {
        // SAFETY: the object's last reference is gone, so no page table maps
        // these frames and nothing else owns them.
        unsafe { frames::free(frame) };
    }
    object.pages.clear();
    LIVE_BYTES.fetch_sub(object.size, Ordering::Relaxed);
}

/// Creates a named object owned by `owner`, the sandbox root of the creating
/// process (`None` for a trusted creator), with one reference for the caller.
pub fn create_owned(name: &str, size: u64, owner: Option<&str>) -> Result<ShmId, i64> {
    // Size zero is valid: `shm_open` creates an empty object and `ftruncate`
    // gives it its size, as POSIX programs expect.
    if !valid_name(name) || size > MAX_BYTES {
        return Err(-22); // EINVAL
    }
    let mut table = TABLE.lock();
    if find(&table, name).is_some() {
        return Err(-17); // EEXIST
    }
    let pages = page_table(page_count(size)).ok_or(-12i64)?; // ENOMEM
    // Only an object that is both unlinked and unreferenced is a free slot. A
    // *named* object with no holders is still a live POSIX name: reusing its
    // slot used to destroy the name another principal could still open, and
    // dropped its frame table without returning the frames. Reuse therefore
    // skips named objects, which stay reachable until `SHM_UNLINK`.
    let slot = match table.iter().position(|object| object.refs == 0 && object.unlinked) {
        Some(slot) => slot,
        None if table.len() < MAX_OBJECTS => {
            table.try_reserve(1).map_err(|_| -12i64)?;
            table.len()
        }
        None => return Err(-12), // ENOMEM
    };
    let generation = match table.get(slot) {
        Some(old) => old.generation.wrapping_add(1).max(1),
        None => 1,
    };
    if let Some(previous) = table.get_mut(slot)
        && !previous.pages.is_empty()
    {
        // Defensive: a reusable slot should already have no frames, so a slot
        // can never be the place a segment's memory is silently lost.
        free_frames(previous);
    }
    let object = Object {
        name: name.to_string(),
        owner: owner.map(ToString::to_string),
        pages,
        size,
        refs: 1,
        mappings: 0,
        unlinked: false,
        generation,
    };
    if slot == table.len() {
        table.push(object);
    } else {
        table[slot] = object;
    }
    drop(table);
    let live = LIVE_BYTES.fetch_add(size, Ordering::Relaxed) + size;
    PEAK_BYTES.fetch_max(live, Ordering::Relaxed);
    CREATED.fetch_add(1, Ordering::Relaxed);
    Ok(ShmId { slot: slot as u16, generation })
}

/// Creates an unlinked object for `MAP_SHARED | MAP_ANONYMOUS`. The caller
/// owns one reference; the mapping takes another, and the creation reference
/// is released immediately afterwards.
pub fn create_anonymous(size: u64) -> Result<ShmId, i64> {
    if size == 0 || size > MAX_BYTES {
        return Err(-22);
    }
    let mut table = TABLE.lock();
    let pages = page_table(page_count(size)).ok_or(-12i64)?;
    // Same rule as `create_owned`: a named object is never displaced, so an
    // anonymous mapping cannot destroy a name another principal still owns.
    let slot = match table.iter().position(|object| object.refs == 0 && object.unlinked) {
        Some(slot) => slot,
        None if table.len() < MAX_OBJECTS => {
            table.try_reserve(1).map_err(|_| -12i64)?;
            table.len()
        }
        None => return Err(-12),
    };
    let generation = match table.get(slot) {
        Some(old) => old.generation.wrapping_add(1).max(1),
        None => 1,
    };
    if let Some(previous) = table.get_mut(slot)
        && !previous.pages.is_empty()
    {
        free_frames(previous);
    }
    let object = Object { name: String::new(), owner: None, pages, size, refs: 1, mappings: 0, unlinked: true, generation };
    if slot == table.len() {
        table.push(object);
    } else {
        table[slot] = object;
    }
    drop(table);
    let live = LIVE_BYTES.fetch_add(size, Ordering::Relaxed) + size;
    PEAK_BYTES.fetch_max(live, Ordering::Relaxed);
    CREATED.fetch_add(1, Ordering::Relaxed);
    Ok(ShmId { slot: slot as u16, generation })
}

/// Opens a named object on behalf of a caller. A restricted caller (`requester`
/// is its sandbox root) may only reach objects created under the same root; a
/// trusted caller sees every name. A descriptor the broker passes explicitly is
/// still the supported way to share an object across the boundary.
pub fn open_checked(name: &str, requester: Option<&str>) -> Result<ShmId, i64> {
    if !valid_name(name) {
        return Err(-22);
    }
    let mut table = TABLE.lock();
    let index = find(&table, name).ok_or(-2i64)?; // ENOENT
    if let Some(root) = requester
        && table[index].owner.as_deref() != Some(root)
    {
        return Err(-13); // EACCES: another principal's object
    }
    let object = &mut table[index];
    object.refs = object.refs.checked_add(1).ok_or(-12i64)?;
    Ok(ShmId { slot: index as u16, generation: object.generation })
}

/// Removes a name on behalf of a caller with the same ownership rule as
/// [`open_checked`]: a restricted process cannot unlink another principal's
/// object, which would otherwise be a denial of service across the boundary.
pub fn unlink_checked(name: &str, requester: Option<&str>) -> Result<(), i64> {
    if !valid_name(name) {
        return Err(-22);
    }
    let mut table = TABLE.lock();
    let index = find(&table, name).ok_or(-2i64)?;
    if let Some(root) = requester
        && table[index].owner.as_deref() != Some(root)
    {
        return Err(-13); // EACCES: another principal's object
    }
    table[index].unlinked = true;
    if table[index].refs == 0 {
        free_frames(&mut table[index]);
    }
    Ok(())
}

/// Drops a descriptor reference; frees the object if it was the last holder of
/// an unlinked object.
pub fn release(id: ShmId) {
    let mut table = TABLE.lock();
    let Some(index) = live(&table, id) else { return };
    table[index].refs -= 1;
    if table[index].refs == 0 && table[index].unlinked {
        free_frames(&mut table[index]);
    }
}

/// Adds a mapping reference. Mappings are counted separately so a truncate can
/// refuse to free frames that a page table still references.
pub fn retain_mapping(id: ShmId) -> bool {
    let mut table = TABLE.lock();
    let Some(index) = live(&table, id) else { return false };
    let object = &mut table[index];
    if object.refs == u32::MAX || object.mappings == u32::MAX {
        return false;
    }
    object.refs += 1;
    object.mappings += 1;
    true
}

/// Drops a mapping reference.
pub fn release_mapping(id: ShmId) {
    let mut table = TABLE.lock();
    let Some(index) = live(&table, id) else { return };
    let object = &mut table[index];
    object.refs -= 1;
    object.mappings = object.mappings.saturating_sub(1);
    if object.refs == 0 && object.unlinked {
        free_frames(&mut table[index]);
    }
}

/// Size in bytes, if the object still exists.
pub fn size(id: ShmId) -> Option<u64> {
    let table = TABLE.lock();
    live(&table, id).map(|index| table[index].size)
}

/// Resizes an object. Growth is always allowed up to [`MAX_BYTES`]; shrinking
/// fails with `EBUSY` while any mapping exists.
pub fn truncate(id: ShmId, size: u64) -> Result<(), i64> {
    if size > MAX_BYTES {
        return Err(-27); // EFBIG
    }
    let mut table = TABLE.lock();
    let index = live(&table, id).ok_or(-9i64)?; // EBADF
    let object = &mut table[index];
    let old_size = object.size;
    let new_pages = page_count(size);
    if new_pages < object.pages.len() {
        if object.mappings != 0 {
            return Err(-16); // EBUSY
        }
        for frame in object.pages.drain(new_pages..).flatten() {
            // SAFETY: the page is beyond the new size and no mapping exists, so
            // no page table refers to this frame.
            unsafe { frames::free(frame) };
        }
    } else {
        // Growth is a userspace request: a refused allocation is an ordinary
        // ENOMEM, never a kernel abort inside `resize`.
        let extra = new_pages - object.pages.len();
        if object.pages.try_reserve(extra).is_err() {
            return Err(-12); // ENOMEM
        }
        object.pages.resize(new_pages, None);
    }
    object.size = size;
    drop(table);
    if size >= old_size {
        let live = LIVE_BYTES.fetch_add(size - old_size, Ordering::Relaxed) + (size - old_size);
        PEAK_BYTES.fetch_max(live, Ordering::Relaxed);
    } else {
        LIVE_BYTES.fetch_sub(old_size - size, Ordering::Relaxed);
    }
    Ok(())
}

/// Physical address of one object page, committing a zeroed frame on first use.
///
/// A page index past the object's size cannot be backed; the caller reports it
/// as a fault (a shrink under an existing mapping is the only way to get here,
/// and a shrink while mapped is already refused).
pub fn page(id: ShmId, index: u64) -> Result<u64, i64> {
    let mut table = TABLE.lock();
    let slot = live(&table, id).ok_or(-9i64)?;
    let object = &mut table[slot];
    let index = usize::try_from(index).map_err(|_| -14i64)?;
    let Some(slot_page) = object.pages.get_mut(index) else { return Err(-14) };
    if let Some(frame) = slot_page {
        return Ok(frame.start_address().as_u64());
    }
    let frame = frames::alloc_user_zeroed().ok_or(-12i64)?;
    // `alloc_user_zeroed` cleared the frame and nothing else can reach it yet.
    *slot_page = Some(frame);
    Ok(frame.start_address().as_u64())
}

/// `(objects, live bytes, peak bytes, created)`.
pub fn stats() -> (usize, u64, u64, u64) {
    let table = TABLE.lock();
    let objects = table.iter().filter(|object| object.refs != 0).count();
    (objects, LIVE_BYTES.load(Ordering::Relaxed), PEAK_BYTES.load(Ordering::Relaxed), CREATED.load(Ordering::Relaxed))
}
