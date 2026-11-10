//! Owned lower-half address spaces: virtual memory areas, demand paging and
//! reference-counted shared runs.
//!
//! The page tables are the source of truth for what is physically present; a
//! [`Vma`] records what the process *reserved* and with which protection. An
//! anonymous reservation therefore costs one VMA and no data frames; a frame is
//! committed by the first access (or by a kernel copy into the range). Every
//! page-table leaf in the lower half belongs to this space, so teardown can free
//! exactly the frames that were installed, including pages whose protection is
//! `PROT_NONE` (mapped supervisor-only so their contents survive).
//!
//! The whole canonical lower half (128 TiB) is available. ELF images, stacks,
//! TLS and the mmap arena live at fixed, non-overlapping windows planned here;
//! the kernel half (PML4 entries 256-511) is copied from the kernel root and is
//! never reachable from user code.

use super::shared::{self, RunId};
use super::shm::{self, ShmId};
use super::{frames, phys_to_virt};
use alloc::vec::Vec;
use core::cell::{Cell, UnsafeCell};
use core::sync::atomic::Ordering;
use x86_64::PhysAddr;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::PhysFrame;

pub const PAGE: u64 = 4096;

/// First user address a mapping may use. The null page is never mapped.
pub const USER_START: u64 = 0x0000_0000_0001_0000;
/// Exclusive top of the canonical lower half. Everything at or above this is
/// the kernel's half of the address space.
pub const USER_END: u64 = 0x0000_8000_0000_0000;
/// Exclusive top of the main program stack (the initial `rsp` starts here).
pub const STACK_TOP: u64 = 0x0000_7fff_ffff_f000;
/// Start of the arena from which `mmap`/`ALLOC` hand out anonymous ranges.
pub const MMAP_BASE: u64 = 0x0000_1000_0000_0000;
/// The arena may not grow into the thread-stack window.
pub const MMAP_LIMIT: u64 = 0x0000_7000_0000_0000;
/// Executable page every address space gets so a signal handler can return.
/// It holds `mov rax, SIGRETURN; int 0x80; ud2` and is never writable.
pub const SIGRETURN_TRAMPOLINE: u64 = 0x0000_7df0_0000_0000;
const SIGRETURN_CODE: [u8; 11] = [0x48, 0xc7, 0xc0, 93, 0, 0, 0, 0xcd, 0x80, 0x0f, 0x0b];

/// Most VMAs one process may hold. Each is a small record; the limit bounds the
/// cost of a lookup and of process teardown against a hostile mapper.
pub const MAX_VMAS: usize = 256;
/// Largest single eager mapping the loader or a stack may install.
pub const MAX_EAGER_PAGES: u64 = 4096;
/// Largest single lazy reservation (16 GiB of virtual space).
pub const MAX_RESERVE_PAGES: u64 = 1 << 22;

const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
const PRESENT: u64 = 1;
const WRITE: u64 = 2;
const USER: u64 = 4;
const HUGE: u64 = 1 << 7;
const NX: u64 = 1 << 63;
/// Virtual gap after each arena allocation: a one-page overrun hits an unmapped
/// page instead of another allocation.
const MMAP_GAP: u64 = 0x1_0000;
const KERNEL_ENTRIES: usize = 256;

/// Access protection of a VMA. Writable memory is always readable; a page is
/// never writable and executable at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prot {
    pub read: bool,
    pub write: bool,
    pub execute: bool,
}

impl Prot {
    pub const RW: Self = Self { read: true, write: true, execute: false };

    pub fn valid(self) -> bool {
        !(self.write && self.execute) && (self.read || !self.write && !self.execute)
    }

    pub fn from_bits(bits: u64) -> Option<Self> {
        let prot = Self { read: bits != 0, write: bits & 2 != 0, execute: bits & 4 != 0 };
        prot.valid().then_some(prot)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VmaKind {
    Anonymous,
    /// Contents were copied from a file at mapping time. The pages are private
    /// and anonymous from then on; no write-back or coherency is promised.
    File,
    /// A mapping of a named shared-memory object. `offset_pages` is the page
    /// inside the object that `start` refers to; the frames are owned by the
    /// object and shared with every other mapping of it.
    Shared {
        object: ShmId,
        offset_pages: u64,
    },
}

#[derive(Clone, Copy, Debug)]
struct Vma {
    start: u64,
    end: u64,
    prot: Prot,
    kind: VmaKind,
    /// True only for ranges created by `mmap`/`ALLOC`/file mappings. The
    /// program's own image, stacks and TLS are not removable or re-protectable
    /// through `MUNMAP`/`MPROTECT`.
    dynamic: bool,
}

/// Why mapping a shared run failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharedMapError {
    /// The range collides with an existing mapping.
    Overlap,
    OutOfMemory,
    /// Misaligned, out of the user range, or not the run's size.
    Invalid,
}

/// Why a shared-object page could not be installed.
enum SharedPageError {
    OutOfMemory,
    Unavailable,
}

fn shared_page_text(error: SharedPageError) -> &'static str {
    match error {
        SharedPageError::OutOfMemory => "out of user frames",
        SharedPageError::Unavailable => "shared page is outside the object",
    }
}

/// A shared run mapped into this space. The space holds one reference to it.
struct SharedMapping {
    start: u64,
    pages: usize,
    run: RunId,
}

/// Result of resolving a user page fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultOutcome {
    /// A zeroed page was committed; the faulting instruction can be retried.
    Resolved,
    /// No VMA covers the address (or the access is impossible).
    Invalid,
    /// The VMA exists but forbids this access (write to read-only, NX, PROT_NONE).
    Protection,
    /// A frame or page-table frame could not be allocated.
    OutOfMemory,
}

/// Frames owned by every Ring 3 address space (data pages and page tables).
static USER_FRAMES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Total frames held by user address spaces right now.
pub fn user_frames() -> u64 {
    USER_FRAMES.load(Ordering::Relaxed)
}

/// A process address space. All methods that mutate page tables or `data_frames`
/// run under the scheduler lock on the one CPU; `copy_in`/`copy_out` may install
/// a page for a lazy range, which is why the table list is interior-mutable.
pub struct AddressSpace {
    root: u64,
    tables: UnsafeCell<Vec<PhysFrame>>,
    data_frames: Cell<u64>,
    /// Sorted by start, non-overlapping, merged where possible.
    vmas: Vec<Vma>,
    /// Shared surfaces. Their frames are not owned by this space, and ordinary
    /// system calls do not treat them as user memory (they are not VMAs).
    shared: Vec<SharedMapping>,
    /// Next address the anonymous arena will hand out.
    mmap_next: u64,
}

fn page_pte(phys: u64, prot: Prot) -> u64 {
    // `PROT_NONE` is present but supervisor-only: the frame and its contents
    // survive an `mprotect`, and any user access still faults.
    phys | PRESENT | if prot.read { USER } else { 0 } | if prot.write { WRITE } else { 0 } | if prot.execute { 0 } else { NX }
}

impl AddressSpace {
    pub fn new(kernel_root: u64) -> Result<Self, &'static str> {
        let root = frames::alloc_user_zeroed().ok_or("out of frames")?;
        // SAFETY: new exclusively owned table, shared kernel-half entries stay
        // supervisor-only and live for the entire kernel lifetime.
        unsafe {
            let dst = phys_to_virt(root.start_address()).as_mut_ptr::<u64>().add(KERNEL_ENTRIES);
            let src = phys_to_virt(PhysAddr::new(kernel_root)).as_ptr::<u64>().add(KERNEL_ENTRIES);
            core::ptr::copy_nonoverlapping(src, dst, KERNEL_ENTRIES);
        }
        USER_FRAMES.fetch_add(1, Ordering::Relaxed);
        let mut space = Self {
            root: root.start_address().as_u64(),
            tables: UnsafeCell::new(alloc::vec![root]),
            data_frames: Cell::new(0),
            vmas: Vec::new(),
            shared: Vec::new(),
            mmap_next: MMAP_BASE,
        };
        // Every process can return from a signal handler: the trampoline is a
        // fixed read-execute page mapped before any user code can run.
        space.map(SIGRETURN_TRAMPOLINE, 1, false, true).map_err(|_| "out of frames for the signal trampoline")?;
        space.load_segment(SIGRETURN_TRAMPOLINE, &SIGRETURN_CODE);
        Ok(space)
    }

    pub fn root(&self) -> u64 {
        self.root
    }

    /// Frames this space owns right now: page tables plus committed data pages.
    pub fn frame_count(&self) -> usize {
        self.table_count() + self.data_frames.get() as usize
    }

    fn table_count(&self) -> usize {
        // SAFETY: the table vector is only appended to, under the scheduler
        // lock; no reference from this call survives it.
        unsafe { (&*self.tables.get()).len() }
    }

    /// Bytes reserved by anonymous VMAs (the process's virtual heap).
    pub fn anonymous_reserved_bytes(&self) -> u64 {
        self.vmas.iter().filter(|v| v.kind == VmaKind::Anonymous).map(|v| v.end - v.start).sum()
    }

    pub fn anonymous_vmas(&self) -> usize {
        self.vmas.iter().filter(|v| v.kind == VmaKind::Anonymous).count()
    }

    /// Largest address the anonymous arena can hand out, for MEMORY_INFO.
    pub fn arena_limit_bytes() -> u64 {
        MMAP_LIMIT - MMAP_BASE
    }

    /// Walks to the leaf entry for `virt`, allocating missing intermediate
    /// tables. Only the lower half is ever passed here.
    fn leaf(&self, virt: u64) -> Result<*mut u64, &'static str> {
        let mut table = self.root;
        for level in (1..=3).rev() {
            let index = ((virt >> (12 + level * 9)) & 511) as usize;
            // SAFETY: owned page-table frame and index in 0..512.
            let entry = unsafe { phys_to_virt(PhysAddr::new(table)).as_mut_ptr::<u64>().add(index) };
            // SAFETY: exclusive access to this address space under the scheduler lock.
            let mut value = unsafe { entry.read() };
            if value & PRESENT == 0 {
                let frame = frames::alloc_user_zeroed().ok_or("out of page-table frames")?;
                // SAFETY: only this space mutates its table vector, under the
                // scheduler lock; the vector may reallocate, so no borrow is held.
                unsafe { (&mut *self.tables.get()).push(frame) };
                USER_FRAMES.fetch_add(1, Ordering::Relaxed);
                value = frame.start_address().as_u64() | PRESENT | WRITE | USER;
                // SAFETY: owned intermediate entry, lower half only.
                unsafe { entry.write(value) };
            }
            table = value & ADDRESS;
        }
        // SAFETY: owned leaf table, index in 0..512.
        Ok(unsafe { phys_to_virt(PhysAddr::new(table)).as_mut_ptr::<u64>().add(((virt >> 12) & 511) as usize) })
    }

    /// Finds a leaf in existing tables without allocating. Only called for a
    /// private mapping owned by this space.
    fn existing_leaf(root: u64, virt: u64) -> Option<*mut u64> {
        let mut table = root;
        for level in (1..=3).rev() {
            let index = ((virt >> (12 + level * 9)) & 511) as usize;
            // SAFETY: root and every followed table belong to this live space;
            // the bounded index names one u64 page-table entry.
            let value = unsafe { phys_to_virt(PhysAddr::new(table)).as_ptr::<u64>().add(index).read() };
            if value & PRESENT == 0 {
                return None;
            }
            if level > 1 && value & HUGE != 0 {
                return None;
            }
            table = value & ADDRESS;
        }
        // SAFETY: the walk found a present leaf table owned by this space.
        Some(unsafe { phys_to_virt(PhysAddr::new(table)).as_mut_ptr::<u64>().add(((virt >> 12) & 511) as usize) })
    }

    fn vma_index(&self, addr: u64) -> Option<usize> {
        let index = self.vmas.partition_point(|vma| vma.start <= addr);
        let index = index.checked_sub(1)?;
        (addr < self.vmas[index].end).then_some(index)
    }

    fn overlaps(&self, start: u64, end: u64) -> bool {
        self.vmas.iter().any(|vma| start < vma.end && vma.start < end)
            || self.shared.iter().any(|m| start < m.start + m.pages as u64 * PAGE && m.start < end)
    }

    fn insert_vma(&mut self, vma: Vma) -> Result<(), &'static str> {
        if self.vmas.len() >= MAX_VMAS {
            return Err("too many memory mappings");
        }
        if self.overlaps(vma.start, vma.end) {
            return Err("mapping overlaps");
        }
        let index = self.vmas.partition_point(|other| other.start < vma.start);
        self.vmas.insert(index, vma);
        Ok(())
    }

    /// Reserves an anonymous range without committing any data frame.
    pub fn reserve(&mut self, pages: u64, prot: Prot) -> Result<u64, &'static str> {
        self.reserve_kind(pages, prot, VmaKind::Anonymous, true)
    }

    /// First free address in the anonymous arena. A freed mapping is reusable:
    /// the legacy `ALLOC`/`FREE` pair guarantees address reuse, and a hole large
    /// enough for the new mapping plus its guard gap is equally good for
    /// `mmap`. The scan is bounded by the VMA limit.
    fn arena_start(&self, pages: u64) -> Result<u64, &'static str> {
        let bytes = pages.checked_mul(PAGE).ok_or("range overflow")?;
        let mut candidate = MMAP_BASE;
        for vma in &self.vmas {
            if vma.start >= MMAP_LIMIT {
                break;
            }
            if vma.end <= candidate {
                continue;
            }
            if vma.start >= candidate {
                let fits_before =
                    candidate.checked_add(bytes).and_then(|end| end.checked_add(MMAP_GAP)).is_some_and(|end| end <= vma.start);
                if fits_before {
                    return Ok(candidate);
                }
            }
            candidate = vma.end.checked_add(MMAP_GAP).ok_or("range overflow")?;
        }
        let end = candidate.checked_add(bytes).ok_or("range overflow")?;
        if candidate < USER_START || end > MMAP_LIMIT {
            return Err("user address space exhausted");
        }
        Ok(candidate)
    }

    fn reserve_kind(&mut self, pages: u64, prot: Prot, kind: VmaKind, dynamic: bool) -> Result<u64, &'static str> {
        if pages == 0 || pages > MAX_RESERVE_PAGES || !prot.valid() {
            return Err("invalid user mapping");
        }
        let start = self.arena_start(pages)?;
        let end = start.checked_add(pages * PAGE).ok_or("range overflow")?;
        self.insert_vma(Vma { start, end, prot, kind, dynamic })?;
        self.mmap_next = end.checked_add(MMAP_GAP).ok_or("range overflow")?;
        Ok(start)
    }

    /// Reserves a user-chosen anonymous range (`MAP_FIXED`). The caller has
    /// already checked alignment; overlap is refused rather than replacing the
    /// existing mapping, so a stray fixed address cannot destroy the image.
    pub fn reserve_fixed(&mut self, start: u64, pages: u64, prot: Prot) -> Result<(), &'static str> {
        if pages == 0 || pages > MAX_RESERVE_PAGES || !prot.valid() || start < USER_START || !start.is_multiple_of(PAGE) {
            return Err("invalid user mapping");
        }
        let end = start.checked_add(pages.checked_mul(PAGE).ok_or("range overflow")?).ok_or("range overflow")?;
        if end > USER_END {
            return Err("invalid user mapping");
        }
        self.insert_vma(Vma { start, end, prot, kind: VmaKind::Anonymous, dynamic: true })
    }

    /// Reserves a range backed by a named shared-memory object. Nothing is
    /// committed here: the first fault on each page installs the object's frame.
    pub fn map_shared_object(
        &mut self,
        pages: u64,
        prot: Prot,
        object: ShmId,
        offset_pages: u64,
        fixed: Option<u64>,
    ) -> Result<u64, &'static str> {
        if pages == 0 || pages > MAX_RESERVE_PAGES || !prot.valid() || prot.execute {
            return Err("invalid shared mapping");
        }
        let object_size = shm::size(object).ok_or("shared memory object is gone")?;
        let object_pages = object_size.div_ceil(PAGE);
        let end_page = offset_pages.checked_add(pages).ok_or("range overflow")?;
        if end_page > object_pages {
            return Err("shared mapping extends past the object");
        }
        let bytes = pages.checked_mul(PAGE).ok_or("range overflow")?;
        let start = match fixed {
            Some(start) => {
                if start < USER_START || !start.is_multiple_of(PAGE) {
                    return Err("invalid shared mapping");
                }
                start
            }
            None => self.arena_start(pages)?,
        };
        let end = start.checked_add(bytes).ok_or("range overflow")?;
        if end > USER_END || self.overlaps(start, end) {
            return Err("user address space exhausted");
        }
        if !shm::retain_mapping(object) {
            return Err("shared memory object is gone");
        }
        if let Err(error) = self.insert_vma(Vma { start, end, prot, kind: VmaKind::Shared { object, offset_pages }, dynamic: true }) {
            shm::release_mapping(object);
            return Err(error);
        }
        if fixed.is_none() {
            self.mmap_next = end.checked_add(MMAP_GAP).ok_or("range overflow")?;
        }
        Ok(start)
    }

    /// Reserves a fixed range. Used by the ELF loader and the stack/TLS layout.
    pub fn reserve_at(&mut self, start: u64, pages: u64, prot: Prot) -> Result<(), &'static str> {
        if pages == 0 || !prot.valid() || start < USER_START || !start.is_multiple_of(PAGE) {
            return Err("invalid user mapping");
        }
        let end = start.checked_add(pages.checked_mul(PAGE).ok_or("range overflow")?).ok_or("range overflow")?;
        if end > USER_END {
            return Err("invalid user mapping");
        }
        self.insert_vma(Vma { start, end, prot, kind: VmaKind::Anonymous, dynamic: false })
    }

    fn commit_page(&self, virt: u64, prot: Prot) -> Result<u64, &'static str> {
        let entry = self.leaf(virt)?;
        // SAFETY: synchronous user-system-call or fault context, under the
        // scheduler lock; no user code runs while the entry changes.
        let value = unsafe { entry.read() };
        if value & PRESENT != 0 {
            return Ok(value & ADDRESS);
        }
        let frame = frames::alloc_user_zeroed().ok_or("out of user frames")?;
        let phys = frame.start_address().as_u64();
        // SAFETY: owned entry, non-overlapping page, W^X enforced by `Prot`.
        unsafe { entry.write(page_pte(phys, prot)) };
        self.data_frames.set(self.data_frames.get() + 1);
        USER_FRAMES.fetch_add(1, Ordering::Relaxed);
        x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
        Ok(phys)
    }

    /// Installs one page of a shared object at `virt`. The object owns the
    /// frame, so nothing is charged to this address space's private frame count.
    fn map_shared_page(&self, virt: u64, object: ShmId, object_page: u64, prot: Prot) -> Result<u64, SharedPageError> {
        let phys = shm::page(object, object_page).map_err(|_| SharedPageError::Unavailable)?;
        let entry = self.leaf(virt).map_err(|_| SharedPageError::OutOfMemory)?;
        // SAFETY: synchronous system-call or fault context under the scheduler
        // lock; only this space mutates its own leaf entries.
        let value = unsafe { entry.read() };
        if value & PRESENT != 0 {
            return Ok(value & ADDRESS);
        }
        // SAFETY: owned leaf, a frame the object keeps alive, W^X by `Prot`.
        unsafe { entry.write(page_pte(phys, prot)) };
        x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
        Ok(phys)
    }

    /// Eagerly maps `pages` zeroed pages at `start`. On failure every page and
    /// the VMA added by this call are removed again.
    pub fn map(&mut self, start: u64, pages: u64, writable: bool, executable: bool) -> Result<(), &'static str> {
        if pages == 0 || pages > MAX_EAGER_PAGES {
            return Err("invalid user mapping");
        }
        let prot = Prot { read: true, write: writable, execute: executable };
        self.reserve_at(start, pages, prot)?;
        let before = self.data_frames.get();
        for index in 0..pages {
            if self.commit_page(start + index * PAGE, prot).is_err() {
                self.free_pages(start, pages);
                self.data_frames.set(before);
                let end = start + pages * PAGE;
                self.vmas.retain(|vma| !(vma.start >= start && vma.end <= end));
                return Err("out of user frames");
            }
        }
        Ok(())
    }

    /// Maps `bytes` (zero filled past their end) as private file-backed pages.
    /// The contents are already a snapshot; no descriptor stays referenced.
    pub fn map_file_contents(&mut self, pages: u64, prot: Prot, bytes: &[u8]) -> Result<u64, &'static str> {
        if pages == 0 || pages > MAX_EAGER_PAGES || !prot.valid() {
            return Err("invalid file mapping");
        }
        let start = self.reserve_kind(pages, prot, VmaKind::File, true)?;
        let before = self.data_frames.get();
        for index in 0..pages {
            let virt = start + index * PAGE;
            let frame = frames::alloc_user_zeroed().ok_or("out of user frames")?;
            let phys = frame.start_address().as_u64();
            let from = (index * PAGE) as usize;
            let to = ((index + 1) * PAGE) as usize;
            let chunk = bytes.get(from..to).unwrap_or(&bytes[from.min(bytes.len())..]);
            // SAFETY: the frame was just allocated and is not mapped anywhere
            // else; the direct map covers it.
            unsafe {
                core::ptr::copy_nonoverlapping(chunk.as_ptr(), phys_to_virt(PhysAddr::new(phys)).as_mut_ptr::<u8>(), chunk.len());
            }
            let entry = match self.leaf(virt) {
                Ok(entry) => entry,
                Err(error) => {
                    // SAFETY: the frame was just allocated and never installed.
                    unsafe { frames::free(frame) };
                    self.free_pages(start, index);
                    self.data_frames.set(before);
                    self.vmas.retain(|vma| vma.start != start);
                    return Err(error);
                }
            };
            // SAFETY: owned leaf, new page, W^X enforced above.
            unsafe { entry.write(page_pte(phys, prot)) };
            self.data_frames.set(self.data_frames.get() + 1);
            USER_FRAMES.fetch_add(1, Ordering::Relaxed);
        }
        Ok(start)
    }

    fn free_pages(&self, start: u64, pages: u64) {
        let active = Cr3::read().0.start_address().as_u64() == self.root;
        for index in 0..pages {
            let virt = start + index * PAGE;
            if let Some(entry) = Self::existing_leaf(self.root, virt) {
                // SAFETY: entry belongs to this space; the caller owns the range.
                let value = unsafe { entry.read() };
                if value & PRESENT != 0 {
                    let shared_page = self.vma_index(virt).is_some_and(|index| matches!(self.vmas[index].kind, VmaKind::Shared { .. }));
                    // SAFETY: synchronous teardown, user code cannot run.
                    unsafe { entry.write(0) };
                    if !shared_page {
                        // SAFETY: a private frame this space installed; the
                        // shared object owns its frames and keeps them alive.
                        unsafe { frames::free(PhysFrame::containing_address(PhysAddr::new(value & ADDRESS))) };
                        self.data_frames.set(self.data_frames.get().saturating_sub(1));
                        USER_FRAMES.fetch_sub(1, Ordering::Relaxed);
                    }
                    if active {
                        x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
                    }
                }
            }
        }
    }

    /// Resolves a user page fault. `error` is the hardware page-fault error code.
    pub fn fault_in(&mut self, addr: u64, error: u64) -> FaultOutcome {
        let virt = addr & !(PAGE - 1);
        let Some(index) = self.vma_index(virt) else { return FaultOutcome::Invalid };
        let vma = self.vmas[index];
        let present = error & 1 != 0;
        let write = error & 2 != 0;
        let fetch = error & 16 != 0;
        // A present entry means the hardware hit its permissions, not a lazy
        // hole: this is a protection violation (including PROT_NONE).
        if present {
            return FaultOutcome::Protection;
        }
        if write && !vma.prot.write || fetch && !vma.prot.execute || !vma.prot.read && !vma.prot.write {
            return FaultOutcome::Protection;
        }
        match vma.kind {
            VmaKind::Shared { object, offset_pages } => {
                let page_offset = (virt - vma.start) / PAGE;
                let Some(object_page) = offset_pages.checked_add(page_offset) else { return FaultOutcome::Invalid };
                match self.map_shared_page(virt, object, object_page, vma.prot) {
                    Ok(_) => FaultOutcome::Resolved,
                    Err(SharedPageError::OutOfMemory) => FaultOutcome::OutOfMemory,
                    Err(SharedPageError::Unavailable) => FaultOutcome::Invalid,
                }
            }
            _ => {
                let present = Self::existing_leaf(self.root, virt).is_some_and(|entry| {
                    // SAFETY: a leaf entry of this address space's page table;
                    // this runs synchronously in the fault path under the
                    // scheduler lock, with no concurrent table mutation.
                    let value = unsafe { entry.read() };
                    value & PRESENT != 0
                });
                if present {
                    return FaultOutcome::Protection;
                }
                match self.commit_page(virt, vma.prot) {
                    Ok(_) => FaultOutcome::Resolved,
                    Err(_) => FaultOutcome::OutOfMemory,
                }
            }
        }
    }

    fn covered(&self, start: u64, end: u64) -> bool {
        let mut addr = start;
        while addr < end {
            let Some(index) = self.vma_index(addr) else { return false };
            addr = self.vmas[index].end.min(end);
        }
        true
    }

    /// Changes the protection of `pages` pages from `start` (`mprotect`). Every
    /// page must already be reserved, otherwise nothing changes.
    pub fn protect(&mut self, start: u64, pages: u64, prot: Prot) -> Result<(), &'static str> {
        if !prot.valid() {
            return Err("write and execute together are refused");
        }
        let end = start.checked_add(pages.checked_mul(PAGE).ok_or("range overflow")?).ok_or("range overflow")?;
        if pages == 0 || !start.is_multiple_of(PAGE) || !self.covered_dynamic(start, end) {
            return Err("range is not mapped");
        }
        let root = self.root;
        let active = Cr3::read().0.start_address().as_u64() == root;
        for index in 0..pages {
            let virt = start + index * PAGE;
            if let Some(entry) = Self::existing_leaf(root, virt) {
                // SAFETY: leaf of a page this space owns; synchronous syscall.
                let value = unsafe { entry.read() };
                if value & PRESENT != 0 {
                    // SAFETY: as above; only the flags change, the frame is the same.
                    unsafe { entry.write(page_pte(value & ADDRESS, prot)) };
                    if active {
                        x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
                    }
                }
            }
        }
        self.split_at(start);
        self.split_at(end);
        for vma in &mut self.vmas {
            if vma.start >= start && vma.end <= end {
                vma.prot = prot;
            }
        }
        self.merge_adjacent();
        Ok(())
    }

    /// Releases a range obtained from `mmap`/`ALLOC`. Pages that were never
    /// touched cost nothing. The program's image and stacks are refused.
    pub fn unmap(&mut self, start: u64, pages: u64) -> Result<(), &'static str> {
        self.unmap_range(start, pages, true)
    }

    /// Releases a kernel-owned fixed mapping (a finished thread's stack or TLS).
    pub fn unmap_fixed(&mut self, start: u64, pages: u64) -> Result<(), &'static str> {
        self.unmap_range(start, pages, false)
    }

    fn unmap_range(&mut self, start: u64, pages: u64, require_dynamic: bool) -> Result<(), &'static str> {
        let end = start.checked_add(pages.checked_mul(PAGE).ok_or("range overflow")?).ok_or("range overflow")?;
        let covered = if require_dynamic { self.covered_dynamic(start, end) } else { self.covered(start, end) };
        if pages == 0 || !start.is_multiple_of(PAGE) || !covered {
            return Err("invalid free range");
        }
        // Split first, so a VMA that only partly covers the range contributes
        // exactly the pieces that are removed.
        self.split_at(start);
        self.split_at(end);
        let mut released: Vec<ShmId> = Vec::new();
        for vma in &self.vmas {
            if vma.start >= start
                && vma.end <= end
                && let VmaKind::Shared { object, .. } = vma.kind
            {
                released.push(object);
            }
        }
        self.free_pages(start, pages);
        self.vmas.retain(|vma| !(vma.start >= start && vma.end <= end));
        for object in released {
            shm::release_mapping(object);
        }
        self.merge_adjacent();
        Ok(())
    }

    /// As [`Self::covered`], but every VMA must also be user-remappable.
    fn covered_dynamic(&self, start: u64, end: u64) -> bool {
        let mut addr = start;
        while addr < end {
            let Some(index) = self.vma_index(addr) else { return false };
            let vma = self.vmas[index];
            if !vma.dynamic {
                return false;
            }
            addr = vma.end.min(end);
        }
        true
    }

    fn split_at(&mut self, addr: u64) {
        let Some(index) = self.vmas.iter().position(|vma| vma.start < addr && addr < vma.end) else { return };
        let vma = self.vmas[index];
        let mut right = vma;
        right.start = addr;
        if let VmaKind::Shared { object, offset_pages } = &mut right.kind {
            *offset_pages += (addr - vma.start) / PAGE;
            // The right half becomes an independently releasable mapping.
            let _ = shm::retain_mapping(*object);
        }
        self.vmas[index].end = addr;
        self.vmas.insert(index + 1, right);
    }

    fn merge_adjacent(&mut self) {
        let mut index = 0;
        while index + 1 < self.vmas.len() {
            let left = self.vmas[index];
            let right = self.vmas[index + 1];
            let same_shared_span = match (left.kind, right.kind) {
                (VmaKind::Shared { object: a, offset_pages: first }, VmaKind::Shared { object: b, offset_pages: second }) => {
                    a == b && first.checked_add((right.start - left.start) / PAGE) == Some(second)
                }
                (a, b) => a == b,
            };
            if left.end == right.start && left.prot == right.prot && same_shared_span && left.dynamic == right.dynamic {
                if let VmaKind::Shared { object, .. } = left.kind {
                    // Two adjacent mappings become one: only one reference is
                    // needed afterwards.
                    shm::release_mapping(object);
                }
                self.vmas[index].end = right.end;
                self.vmas.remove(index + 1);
            } else {
                index += 1;
            }
        }
    }

    /// Checks that every page of `[addr, addr + len)` is backed by a VMA that
    /// permits the access. Lazy pages count as valid: the copy that follows
    /// commits them. Shared surfaces are deliberately not ordinary user memory.
    pub fn validate(&self, addr: u64, len: usize, write: bool) -> bool {
        if len == 0 {
            return addr < USER_END;
        }
        let Some(end) = addr.checked_add(len as u64) else { return false };
        if addr < USER_START || end > USER_END {
            return false;
        }
        let mut check = addr & !(PAGE - 1);
        while check < end {
            let Some(index) = self.vma_index(check) else { return false };
            let vma = self.vmas[index];
            if !vma.prot.read || write && !vma.prot.write {
                return false;
            }
            check = vma.end.min(end);
        }
        true
    }

    /// Whether a user instruction page is mapped executable.
    pub fn is_executable(&self, addr: u64) -> bool {
        addr < USER_END && self.vma_index(addr & !(PAGE - 1)).is_some_and(|index| self.vmas[index].prot.execute)
    }

    pub fn copy_in(&self, addr: u64, out: &mut [u8]) -> Result<(), &'static str> {
        if !self.validate(addr, out.len(), false) {
            return Err("invalid user buffer");
        }
        self.copy(addr, out.as_mut_ptr(), out.len(), false)
    }

    pub fn copy_out(&self, addr: u64, data: &[u8]) -> Result<(), &'static str> {
        if !self.validate(addr, data.len(), true) {
            return Err("invalid user buffer");
        }
        self.copy(addr, data.as_ptr().cast_mut(), data.len(), true)
    }

    /// Physical address of `page` for a copy, committing a lazy page first.
    fn ensure_page(&self, page: u64, write: bool) -> Result<u64, &'static str> {
        let Some(index) = self.vma_index(page) else { return Err("invalid user buffer") };
        let vma = self.vmas[index];
        let prot = vma.prot;
        if !prot.read || write && !prot.write {
            return Err("invalid user buffer");
        }
        if let Some(entry) = Self::existing_leaf(self.root, page) {
            // SAFETY: entry of this space's leaf table.
            let value = unsafe { entry.read() };
            if value & PRESENT != 0 {
                if value & USER == 0 || write && value & WRITE == 0 {
                    return Err("invalid user buffer");
                }
                return Ok(value & ADDRESS);
            }
        }
        if let VmaKind::Shared { object, offset_pages } = vma.kind {
            let object_page = offset_pages.checked_add((page - vma.start) / PAGE).ok_or("invalid user buffer")?;
            return self.map_shared_page(page, object, object_page, prot).map_err(shared_page_text);
        }
        self.commit_page(page, prot)
    }

    // Copies are performed through HHDM aliases, even while another CR3 is active.
    fn copy(&self, mut addr: u64, mut buffer: *mut u8, mut len: usize, to_user: bool) -> Result<(), &'static str> {
        while len > 0 {
            let page = addr & !(PAGE - 1);
            let offset = addr - page;
            let phys = self.ensure_page(page, to_user)?;
            let n = len.min((PAGE - offset) as usize);
            let target = phys_to_virt(PhysAddr::new(phys + offset)).as_mut_ptr::<u8>();
            // SAFETY: complete range validated before copying; owned physical
            // pages do not alias the kernel buffer. The single-CPU scheduler
            // lock keeps sibling threads from changing mappings during a copy.
            unsafe {
                if to_user {
                    core::ptr::copy_nonoverlapping(buffer, target, n);
                } else {
                    core::ptr::copy_nonoverlapping(target, buffer, n);
                }
                buffer = buffer.add(n);
            }
            addr += n as u64;
            len -= n;
        }
        Ok(())
    }

    pub fn load_segment(&self, addr: u64, data: &[u8]) {
        assert!(self.validate(addr, data.len(), false), "loader segment is not mapped");
        // The loader fills read-only text before the process runs, so it writes
        // through the page tables without the VMA's write permission. Every
        // page was materialized by the eager `map` that created the segment.
        let mut address = addr;
        let mut rest = data;
        while !rest.is_empty() {
            let page = address & !(PAGE - 1);
            let offset = address - page;
            let entry = Self::existing_leaf(self.root, page).expect("loader page was mapped eagerly");
            // SAFETY: the entry belongs to this space and is present; the loader
            // owns the segment until the process starts.
            let value = unsafe { entry.read() };
            assert!(value & PRESENT != 0, "loader page was mapped eagerly");
            let take = rest.len().min((PAGE - offset) as usize);
            // SAFETY: the frame is owned by this space; the loader is the only writer.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    rest.as_ptr(),
                    phys_to_virt(PhysAddr::new(value & ADDRESS) + offset).as_mut_ptr::<u8>(),
                    take,
                );
            }
            address += take as u64;
            rest = &rest[take..];
        }
    }

    /// Maps all of `run` at `start` (page aligned, inside the user range) as
    /// user read/write memory that is never executable, and takes a reference
    /// to it. The frames stay owned by the run, not by this space.
    pub fn map_shared(&mut self, start: u64, run: RunId, pages: usize) -> Result<(), SharedMapError> {
        let bytes = (pages as u64).checked_mul(PAGE).ok_or(SharedMapError::Invalid)?;
        let end = start.checked_add(bytes).ok_or(SharedMapError::Invalid)?;
        if pages == 0 || start < USER_START || !start.is_multiple_of(PAGE) || end > USER_END {
            return Err(SharedMapError::Invalid);
        }
        if self.overlaps(start, end) || self.shared.iter().any(|m| start < m.start + m.pages as u64 * PAGE && m.start < end) {
            return Err(SharedMapError::Overlap);
        }
        self.shared.try_reserve(1).map_err(|_| SharedMapError::OutOfMemory)?;
        let (base, run_pages) = shared::extent(run).ok_or(SharedMapError::Invalid)?;
        if run_pages != pages || !shared::retain(run) {
            return Err(SharedMapError::Invalid);
        }
        for index in 0..pages {
            let virt = start + index as u64 * PAGE;
            match self.leaf(virt) {
                // SAFETY: an entry of this space's own tables for a page no
                // other mapping uses; the frame belongs to the run, which this
                // function holds a reference to.
                Ok(entry) => unsafe { entry.write((base + index as u64 * PAGE) | PRESENT | USER | WRITE | NX) },
                Err(_) => {
                    for done in 0..index {
                        if let Some(entry) = Self::existing_leaf(self.root, start + done as u64 * PAGE) {
                            // SAFETY: undoing entries written above; never reached user code.
                            unsafe { entry.write(0) };
                        }
                    }
                    shared::release(run);
                    return Err(SharedMapError::OutOfMemory);
                }
            }
        }
        self.shared.push(SharedMapping { start, pages, run });
        Ok(())
    }

    /// Clears the page-table entries of a shared mapping (and the TLB if this
    /// space is the active one).
    fn clear_shared(&self, start: u64, pages: usize) {
        let active = Cr3::read().0.start_address().as_u64() == self.root;
        for index in 0..pages {
            let virt = start + index as u64 * PAGE;
            if let Some(entry) = Self::existing_leaf(self.root, virt) {
                // SAFETY: an entry of this space's own tables.
                unsafe { entry.write(0) };
                if active {
                    x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
                }
            }
        }
    }

    /// Removes this space's mapping of `run` and drops its reference. Returns
    /// false if the run was not mapped here.
    pub fn unmap_shared(&mut self, run: RunId) -> bool {
        let Some(index) = self.shared.iter().position(|m| m.run == run) else { return false };
        let mapping = self.shared.swap_remove(index);
        self.clear_shared(mapping.start, mapping.pages);
        shared::release(mapping.run);
        true
    }

    /// Unmaps every shared surface. Used when the process ends, so the frames
    /// return to the allocator as soon as the window server has let go too.
    pub fn release_all_shared(&mut self) {
        while let Some(mapping) = self.shared.pop() {
            self.clear_shared(mapping.start, mapping.pages);
            shared::release(mapping.run);
        }
    }

    /// Clears and releases every shared-object VMA. Runs before the frame walk
    /// in `Drop`: those frames belong to the object, not to this space.
    fn detach_shared_vmas(&mut self) {
        let active = Cr3::read().0.start_address().as_u64() == self.root;
        let vmas = core::mem::take(&mut self.vmas);
        for vma in vmas {
            if let VmaKind::Shared { object, .. } = vma.kind {
                let mut virt = vma.start;
                while virt < vma.end {
                    if let Some(entry) = Self::existing_leaf(self.root, virt) {
                        // SAFETY: a leaf of this space; the frames stay alive in
                        // the object and are not freed here.
                        unsafe { entry.write(0) };
                        if active {
                            x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
                        }
                    }
                    virt += PAGE;
                }
                shm::release_mapping(object);
            }
        }
    }

    /// Frees every data frame present in the lower half. Called only from Drop,
    /// after shared mappings have been detached, so all remaining leaves are
    /// frames this space owns.
    fn release_user_frames(&mut self) {
        let hhdm = super::hhdm_offset();
        for index in 0..KERNEL_ENTRIES {
            // SAFETY: root is this space's PML4 and index is in range.
            let value = unsafe { ((hhdm + self.root) as *const u64).add(index).read() };
            if value & PRESENT == 0 || value & HUGE != 0 {
                continue;
            }
            self.release_table(value & ADDRESS, 3, (index as u64) << 39);
        }
    }

    fn release_table(&mut self, table: u64, level: u32, base: u64) {
        let hhdm = super::hhdm_offset();
        for index in 0..512u64 {
            // SAFETY: `table` is a page-table frame in the direct map; the index
            // is bounded by 512 entries.
            let value = unsafe { ((hhdm + table) as *const u64).add(index as usize).read() };
            if value & PRESENT == 0 {
                continue;
            }
            let phys = value & ADDRESS;
            if level == 3 || level == 2 {
                if value & HUGE != 0 {
                    continue; // user mappings never use large pages
                }
                let next_base = base + (index << (if level == 3 { 30 } else { 21 }));
                self.release_table(phys, level - 1, next_base);
            } else {
                // SAFETY: a leaf frame this space installed and no other space owns.
                unsafe { frames::free(PhysFrame::containing_address(PhysAddr::new(phys))) };
            }
        }
    }
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        assert_ne!(Cr3::read().0.start_address().as_u64(), self.root, "freeing active address space");
        // Detach shared mappings first: their frames belong to the object or
        // run, not to this space, and must not be freed by the walk below.
        self.detach_shared_vmas();
        self.release_all_shared();
        self.release_user_frames();
        // SAFETY: `tables` is an `UnsafeCell` owned by this space and no other
        // reference to it is alive during teardown; the scheduler lock excludes
        // another mapping operation on this address space.
        let tables = unsafe { &mut *self.tables.get() };
        USER_FRAMES.fetch_sub((tables.len() + self.data_frames.get() as usize) as u64, Ordering::Relaxed);
        for &table in tables.iter().rev() {
            // SAFETY: all user mappings are dead; kernel half not owned/freed.
            unsafe { frames::free(table) };
        }
    }
}
