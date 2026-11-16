//! A bounded, frame-backed page cache for regular files.
//!
//! Files are identified by their normalised VFS path (the VFS has no inode
//! handles). A cached file owns one physical frame per present page. Shared
//! mappings point their page-table entries directly at those frames, so every
//! mapping of the same path observes the same bytes. Clean unpinned files are
//! evicted when the cache is full; dirty or mapped files are never discarded
//! silently.
//!
//! The cache deliberately does not perform I/O itself. The kernel filesystem
//! layer loads data into it and writes dirty snapshots back through the VFS.
//! This keeps sleeping disk operations out of the page-fault path.

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};
use x86_64::structures::paging::PhysFrame;

use super::{frames, phys_to_virt};
use crate::sync::SpinLock;

pub const PAGE: u64 = 4096;
/// Largest file that may be cached or mapped. The limit is resource-based in
/// the sense that the cache also has a global frame budget; it is deliberately
/// below the virtual arena limit.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CACHE_PAGES: usize = (64 * 1024 * 1024) / PAGE as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheId(u64);

#[derive(Clone, Copy)]
struct CachedPage {
    frame: PhysFrame,
    dirty: bool,
    version: u64,
}

struct CachedFile {
    id: u64,
    path: String,
    /// Size of the file as last known by the cache. Pages can extend past
    /// `size` for mappings beyond EOF; their bytes are zero and are not written
    /// back unless the file grows.
    size: u64,
    pages: Vec<Option<CachedPage>>,
    mappings: u32,
    /// A truncation, removal or rename is in progress. No new mapping may be
    /// created and the file may not be evicted until it ends, so "nobody maps
    /// this file" stays true between the check and the change (TOS-1.2-S1).
    exclusive: bool,
}

struct Cache {
    files: Vec<CachedFile>,
    next_id: u64,
    cached_pages: usize,
}

static CACHE: SpinLock<Cache> = SpinLock::new("page-cache", Cache { files: Vec::new(), next_id: 1, cached_pages: 0 });
static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static WRITEBACKS: AtomicU64 = AtomicU64::new(0);

/// A dirty page snapshot passed to the filesystem layer for writeback.
pub struct FlushPage {
    pub offset: u64,
    pub bytes: Vec<u8>,
    pub page: usize,
    pub version: u64,
}

impl Cache {
    fn index(&self, id: CacheId) -> Option<usize> {
        self.files.iter().position(|file| file.id == id.0)
    }

    fn drop_file(&mut self, index: usize) {
        let file = self.files.remove(index);
        for page in file.pages.into_iter().flatten() {
            // SAFETY: the cache exclusively owns a frame that no mapping can
            // reference: eviction only chooses files with `mappings == 0`.
            unsafe { frames::free(page.frame) };
            self.cached_pages = self.cached_pages.saturating_sub(1);
        }
    }

    /// Makes room by evicting clean, unmapped files. Dirty files are retained
    /// so a crash or pressure cannot silently discard unpersisted data.
    fn make_room(&mut self, wanted: usize) -> bool {
        while self.cached_pages + wanted > MAX_CACHE_PAGES {
            let candidate = self
                .files
                .iter()
                .position(|file| file.mappings == 0 && !file.exclusive && file.pages.iter().flatten().all(|page| !page.dirty));
            match candidate {
                Some(index) => self.drop_file(index),
                None => return false,
            }
        }
        true
    }
}

fn page_count(size: u64) -> usize {
    size.div_ceil(PAGE) as usize
}

fn copy_into(page: PhysFrame, offset: usize, bytes: &[u8]) {
    // SAFETY: the frame is cache-owned; the direct map covers all RAM and the
    // offset/length are bounded by the caller to one page.
    unsafe {
        let dst = phys_to_virt(page.start_address()).as_mut_ptr::<u8>().add(offset);
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
    }
}

fn copy_out(page: PhysFrame, offset: usize, output: &mut [u8]) {
    // SAFETY: as above; `output` cannot overlap the direct-map frame because it
    // is a kernel or VFS buffer.
    unsafe {
        let src = phys_to_virt(page.start_address()).as_ptr::<u8>().add(offset);
        core::ptr::copy_nonoverlapping(src, output.as_mut_ptr(), output.len());
    }
}

fn zero_page(page: PhysFrame) {
    // SAFETY: cache-owned frame, direct-mapped, exactly one page.
    unsafe { core::ptr::write_bytes(phys_to_virt(page.start_address()).as_mut_ptr::<u8>(), 0, PAGE as usize) };
}

/// Installs a complete file image, or returns the existing cache identity.
/// Existing dirty contents win over `data`: a mapping is authoritative until
/// it is explicitly flushed.
pub fn install(path: &str, data: &[u8]) -> Option<CacheId> {
    if data.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    let mut cache = CACHE.lock();
    if let Some(index) = cache.files.iter().position(|file| file.path == path) {
        return Some(CacheId(cache.files[index].id));
    }
    let count = page_count(data.len() as u64);
    if !cache.make_room(count) {
        return None;
    }
    let mut pages: Vec<Option<CachedPage>> = Vec::new();
    pages.try_reserve_exact(count).ok()?;
    for index in 0..count {
        let Some(frame) = frames::alloc_zeroed() else {
            for page in pages.into_iter().flatten() {
                // SAFETY: freshly allocated and not published.
                unsafe { frames::free(page.frame) };
            }
            return None;
        };
        let from = index * PAGE as usize;
        let to = (from + PAGE as usize).min(data.len());
        copy_into(frame, 0, &data[from..to]);
        pages.push(Some(CachedPage { frame, dirty: false, version: 0 }));
    }
    let id = cache.next_id;
    cache.next_id = cache.next_id.checked_add(1)?;
    cache.cached_pages += count;
    cache.files.push(CachedFile { id, path: path.into(), size: data.len() as u64, pages, mappings: 0, exclusive: false });
    Some(CacheId(id))
}

pub fn id_for_path(path: &str) -> Option<CacheId> {
    let cache = CACHE.lock();
    cache.files.iter().find(|file| file.path == path).map(|file| CacheId(file.id))
}

pub fn path(id: CacheId) -> Option<String> {
    let cache = CACHE.lock();
    cache.files.get(cache.index(id)?).map(|file| file.path.clone())
}

pub fn size(id: CacheId) -> Option<u64> {
    let cache = CACHE.lock();
    Some(cache.files.get(cache.index(id)?)?.size)
}

pub fn pages(id: CacheId) -> Option<usize> {
    let cache = CACHE.lock();
    Some(cache.files.get(cache.index(id)?)?.pages.len())
}

pub fn retain(id: CacheId) -> bool {
    let mut cache = CACHE.lock();
    let Some(index) = cache.index(id) else { return false };
    let Some(file) = cache.files.get_mut(index) else { return false };
    if file.exclusive {
        return false;
    }
    file.mappings = match file.mappings.checked_add(1) {
        Some(value) => value,
        None => return false,
    };
    true
}

pub fn release(id: CacheId) {
    let mut cache = CACHE.lock();
    if let Some(index) = cache.index(id) {
        cache.files[index].mappings = cache.files[index].mappings.saturating_sub(1);
    }
}

/// Extends a cached file with zero pages. The logical file size is unchanged;
/// this is used for a shared mapping that reaches beyond EOF.
pub fn extend(id: CacheId, wanted: usize) -> bool {
    let mut cache = CACHE.lock();
    let Some(index) = cache.index(id) else { return false };
    let have = cache.files[index].pages.len();
    if wanted <= have {
        return true;
    }
    let extra = wanted - have;
    if !cache.make_room(extra) {
        return false;
    }
    let mut allocated = Vec::new();
    if allocated.try_reserve_exact(extra).is_err() {
        return false;
    }
    for _ in 0..extra {
        let Some(frame) = frames::alloc_zeroed() else {
            for page in allocated {
                // SAFETY: newly allocated and not published.
                unsafe { frames::free(page) };
            }
            return false;
        };
        allocated.push(frame);
    }
    for frame in allocated {
        cache.files[index].pages.push(Some(CachedPage { frame, dirty: false, version: 0 }));
        cache.cached_pages += 1;
    }
    true
}

/// Physical frame backing `page`, if the page exists. Callers must hold a
/// mapping reference to the cache identity.
pub fn frame(id: CacheId, page: usize) -> Option<u64> {
    let cache = CACHE.lock();
    let index = cache.index(id)?;
    cache.files[index].pages.get(page)?.as_ref().map(|page| page.frame.start_address().as_u64())
}

pub fn read(id: CacheId, output: &mut [u8], offset: u64) -> Option<usize> {
    let cache = CACHE.lock();
    let index = cache.index(id)?;
    let file = cache.files.get(index)?;
    // A truncate/remove/rename claim owns the file's size transition. The
    // VFS is authoritative while the claim is held; reading the old cache
    // image here could return bytes beyond the new EOF. Falling through to
    // the VFS makes the concurrent read observe one complete state.
    if file.exclusive {
        return None;
    }
    let start = usize::try_from(offset).ok()?.min(file.size as usize);
    let count = output.len().min(file.size as usize - start);
    let mut done = 0;
    while done < count {
        let absolute = start + done;
        let page_index = absolute / PAGE as usize;
        let within = absolute % PAGE as usize;
        let take = (PAGE as usize - within).min(count - done);
        let page = file.pages.get(page_index)?.as_ref()?;
        copy_out(page.frame, within, &mut output[done..done + take]);
        done += take;
    }
    HITS.fetch_add(1, Ordering::Relaxed);
    Some(count)
}

/// Updates cached bytes and marks every touched page dirty. The caller has
/// already committed the same write through the VFS; the dirty state remains
/// so a later `msync`/`fsync` can reconcile mappings that write concurrently.
pub fn write(id: CacheId, data: &[u8], offset: u64) -> Option<usize> {
    let end = offset.checked_add(data.len() as u64)?;
    let mut cache = CACHE.lock();
    let index = cache.index(id)?;
    let needed = page_count(end.max(cache.files[index].size));
    let have = cache.files[index].pages.len();
    if needed > have {
        let extra = needed - have;
        if !cache.make_room(extra) {
            return None;
        }
        let mut allocated = Vec::new();
        allocated.try_reserve_exact(extra).ok()?;
        for _ in 0..extra {
            let Some(frame) = frames::alloc_zeroed() else {
                for page in allocated {
                    // SAFETY: newly allocated and unpublished.
                    unsafe { frames::free(page) };
                }
                return None;
            };
            allocated.push(frame);
        }
        for frame in allocated {
            cache.files[index].pages.push(Some(CachedPage { frame, dirty: false, version: 0 }));
            cache.cached_pages += 1;
        }
    }
    let file = &mut cache.files[index];
    let mut done = 0;
    while done < data.len() {
        let absolute = offset as usize + done;
        let page_index = absolute / PAGE as usize;
        let within = absolute % PAGE as usize;
        let take = (PAGE as usize - within).min(data.len() - done);
        let page = file.pages.get_mut(page_index)?.as_mut()?;
        copy_into(page.frame, within, &data[done..done + take]);
        page.dirty = true;
        page.version = page.version.wrapping_add(1);
        done += take;
    }
    file.size = file.size.max(end);
    Some(data.len())
}

/// Claims the file for a truncation, removal or rename. Succeeds only while no
/// shared mapping exists, and from then until [`end_exclusive`] no mapping can
/// be created, so the caller may change the file without a mapping appearing
/// between its check and its change. Returns false if the file is mapped or
/// already claimed.
pub fn begin_exclusive(id: CacheId) -> bool {
    let mut cache = CACHE.lock();
    let Some(index) = cache.index(id) else { return false };
    let file = &mut cache.files[index];
    if file.mappings != 0 || file.exclusive {
        return false;
    }
    file.exclusive = true;
    true
}

/// Ends the claim made by [`begin_exclusive`]. A file that was dropped in the
/// meantime has nothing to release.
pub fn end_exclusive(id: CacheId) {
    let mut cache = CACHE.lock();
    if let Some(index) = cache.index(id) {
        cache.files[index].exclusive = false;
    }
}

/// True while a shared mapping can still reach this file's cache frames.
pub fn mapped(id: CacheId) -> bool {
    let cache = CACHE.lock();
    cache.index(id).is_some_and(|index| cache.files[index].mappings != 0)
}

/// Applies a filesystem truncation to the cached image. Refuses to release
/// frames while a shared mapping still references them; the caller must unmap
/// first so this cannot become a use-after-free.
pub fn truncate(id: CacheId, size: u64) -> bool {
    let mut cache = CACHE.lock();
    let Some(index) = cache.index(id) else { return false };
    if cache.files[index].mappings != 0 {
        return false;
    }
    let count = page_count(size);
    while cache.files[index].pages.len() > count {
        if let Some(page) = cache.files[index].pages.pop().flatten() {
            // SAFETY: removed from the cache; no mapping may reach a page
            // beyond the file size after truncation (faults are revalidated).
            unsafe { frames::free(page.frame) };
            cache.cached_pages = cache.cached_pages.saturating_sub(1);
        }
    }
    if let Some(page) = cache.files[index].pages.get(count.saturating_sub(1)).and_then(|p| p.as_ref()) {
        let tail = (size % PAGE) as usize;
        if tail != 0 {
            // SAFETY: zero the part of the last page beyond the new EOF.
            unsafe {
                core::ptr::write_bytes(phys_to_virt(page.frame.start_address()).as_mut_ptr::<u8>().add(tail), 0, PAGE as usize - tail)
            };
        }
    }
    cache.files[index].size = size;
    true
}

/// Replaces a cached file after a whole-file write. Existing mappings observe
/// the new contents; there is no second stale copy.
pub fn replace(id: CacheId, data: &[u8]) -> bool {
    if data.len() as u64 > MAX_FILE_BYTES {
        return false;
    }
    let mut cache = CACHE.lock();
    let Some(index) = cache.index(id) else { return false };
    let needed = page_count(data.len() as u64);
    let have = cache.files[index].pages.len();
    if needed > have {
        let extra = needed - have;
        if !cache.make_room(extra) {
            return false;
        }
        let mut allocated = Vec::new();
        if allocated.try_reserve_exact(extra).is_err() {
            return false;
        }
        for _ in 0..extra {
            let Some(frame) = frames::alloc_zeroed() else {
                for page in allocated {
                    // SAFETY: newly allocated and unpublished.
                    unsafe { frames::free(page) };
                }
                return false;
            };
            allocated.push(frame);
        }
        for frame in allocated {
            cache.files[index].pages.push(Some(CachedPage { frame, dirty: false, version: 0 }));
            cache.cached_pages += 1;
        }
    }
    // A live shared mapping can still reference tail frames. Keep those
    // frames allocated when shrinking; the cache size falls immediately and
    // writeback ignores pages beyond EOF. They are released when the last
    // mapping goes away.
    while cache.files[index].mappings == 0 && cache.files[index].pages.len() > needed {
        if let Some(page) = cache.files[index].pages.pop().flatten() {
            // SAFETY: removed from the cache and unreachable from any PTE.
            unsafe { frames::free(page.frame) };
            cache.cached_pages = cache.cached_pages.saturating_sub(1);
        }
    }
    let file = &mut cache.files[index];
    for (index, page) in file.pages.iter().enumerate().take(needed) {
        let Some(slot) = page else { continue };
        let from = index * PAGE as usize;
        let to = (from + PAGE as usize).min(data.len());
        zero_page(slot.frame);
        copy_into(slot.frame, 0, &data[from..to]);
    }
    file.size = data.len() as u64;
    true
}

/// Copies every dirty page in `[start_page, start_page + count)` for writeback.
pub fn flush_snapshot(id: CacheId, start_page: usize, count: usize) -> Option<Vec<FlushPage>> {
    let cache = CACHE.lock();
    let file = cache.files.get(cache.index(id)?)?;
    let mut pages = Vec::new();
    let end = start_page.saturating_add(count).min(file.pages.len());
    for page_index in start_page..end {
        let Some(page) = file.pages[page_index].as_ref() else { continue };
        if !page.dirty {
            continue;
        }
        let offset = page_index as u64 * PAGE;
        if offset >= file.size {
            continue;
        }
        let length = (file.size - offset).min(PAGE) as usize;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).ok()?;
        bytes.resize(length, 0);
        copy_out(page.frame, 0, &mut bytes);
        pages.push(FlushPage { offset, bytes, page: page_index, version: page.version });
    }
    Some(pages)
}

pub fn mark_flushed(id: CacheId, pages: &[FlushPage]) {
    let mut cache = CACHE.lock();
    let Some(index) = cache.index(id) else { return };
    for flushed in pages {
        if let Some(slot) = cache.files[index].pages.get_mut(flushed.page).and_then(|p| p.as_mut())
            && slot.version == flushed.version
        {
            slot.dirty = false;
        }
    }
    WRITEBACKS.fetch_add(pages.len() as u64, Ordering::Relaxed);
}

/// Removes a name from the cache when its last mapping is gone. A file that is
/// still mapped keeps its frames alive; deletion does not invalidate mappings.
pub fn invalidate_path(path: &str) {
    let mut cache = CACHE.lock();
    if let Some(index) = cache.files.iter().position(|file| file.path == path && file.mappings == 0) {
        cache.drop_file(index);
    }
}

pub fn rename_path(old: &str, new: &str) {
    let mut cache = CACHE.lock();
    if let Some(file) = cache.files.iter_mut().find(|file| file.path == old) {
        file.path = new.into();
    }
}

pub fn note_miss() {
    MISSES.fetch_add(1, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug)]
pub struct CacheStats {
    pub files: usize,
    pub pages: usize,
    pub bytes: u64,
    pub hits: u64,
    pub misses: u64,
    pub writebacks: u64,
}

pub fn stats() -> CacheStats {
    let cache = CACHE.lock();
    CacheStats {
        files: cache.files.len(),
        pages: cache.cached_pages,
        bytes: cache.cached_pages as u64 * PAGE,
        hits: HITS.load(Ordering::Relaxed),
        misses: MISSES.load(Ordering::Relaxed),
        writebacks: WRITEBACKS.load(Ordering::Relaxed),
    }
}

pub fn stats_text() -> String {
    let stats = stats();
    alloc::format!(
        "files={}\npages={}\nbytes={}\nmax_bytes={}\nhits={}\nmisses={}\nwritebacks={}\n",
        stats.files,
        stats.pages,
        stats.bytes,
        MAX_CACHE_PAGES as u64 * PAGE,
        stats.hits,
        stats.misses,
        stats.writebacks
    )
}
