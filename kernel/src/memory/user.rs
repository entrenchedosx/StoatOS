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
//! TLS and the mmap arena live in non-overlapping windows planned here; each
//! process randomizes its offset inside every window. The kernel half (PML4
//! entries 256-511) is copied from the kernel root and is never reachable from
//! user code.

use super::page_cache::{self, CacheId};
use super::shared::{self, RunId};
use super::shm::{self, ShmId};
use super::{frames, phys_to_virt};
use crate::sync::SpinLock;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::cell::{Cell, UnsafeCell};
use core::sync::atomic::{AtomicU64, Ordering};
use x86_64::PhysAddr;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::PhysFrame;

pub const PAGE: u64 = 4096;

/// First user address a mapping may use. The null page is never mapped.
pub const USER_START: u64 = 0x0000_0000_0001_0000;
/// Exclusive top of the canonical lower half. Everything at or above this is
/// the kernel's half of the address space.
pub const USER_END: u64 = 0x0000_8000_0000_0000;
/// Exclusive top of the main program stack before ASLR (the initial `rsp`
/// starts below the per-process slide).
pub const STACK_TOP: u64 = 0x0000_7fff_ffff_f000;
/// Start of the arena from which `mmap`/`ALLOC` hand out anonymous ranges
/// before ASLR.
pub const MMAP_BASE: u64 = 0x0000_1000_0000_0000;
/// The arena may not grow into the thread-stack window.
pub const MMAP_LIMIT: u64 = 0x0000_7000_0000_0000;
/// Thread stacks are carved down from here; ASLR moves the whole window.
pub const THREAD_STACK_TOP: u64 = 0x0000_7ff0_0000_0000;
pub const THREAD_STACK_STRIDE: u64 = 0x2_0000;
/// Thread-local storage slots live just below the thread-stack window, far
/// above the mmap arena and below the main stack.
pub const TLS_WINDOW: u64 = 0x0000_7e00_0000_0000;
pub const TLS_STRIDE: u64 = 0x1_0000;
pub const TLS_PAGES: u64 = 4;

/// Per-process layout randomization. Each region moves by its own amount, so
/// learning one address does not disclose where the next region starts. The
/// slides are page-aligned (2 MiB for the mmap arena, 64 KiB for TLS) and never
/// zero, so a process never runs at the unrandomised ABI addresses. Fork copies
/// the layout because the child's pages must stay at the parent's addresses;
/// exec creates a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserLayout {
    stack_slide: u64,
    mmap_slide: u64,
    tls_slide: u64,
    thread_slide: u64,
}

const STACK_ASLR_RANGE: u64 = 0x0800_0000; // 128 MiB, 1 MiB slots
const MMAP_ASLR_RANGE: u64 = 0x4000_0000; // 1 GiB, 2 MiB slots
const TLS_ASLR_RANGE: u64 = 0x4000_0000; // 1 GiB, 64 KiB slots
const THREAD_ASLR_RANGE: u64 = 0x0800_0000; // 128 MiB, 1 MiB slots
const MMAP_ASLR_ALIGN: u64 = 0x20_0000;
const STACK_ASLR_ALIGN: u64 = 0x10_0000;

/// Fallback sequence when the entropy source is not ready. It still gives each
/// space a different layout, but is predictable; the kernel CSPRNG is the
/// preferred source and is ready long before the first user process.
static LAYOUT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn layout_entropy() -> u64 {
    let mut raw = [0u8; 8];
    if crate::random::fill(&mut raw).is_ok() {
        u64::from_le_bytes(raw)
    } else {
        LAYOUT_SEQUENCE.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ crate::time::tsc_now()
    }
}

fn layout_slide(entropy: u64, range: u64, align: u64) -> u64 {
    // Excluding slot zero keeps the fixed ABI addresses from being a valid
    // outcome even when the entropy source returns zero.
    let slots = (range / align).max(2);
    let index = entropy % slots;
    (if index == 0 { 1 } else { index }) * align
}

impl UserLayout {
    pub fn random() -> Self {
        Self {
            stack_slide: layout_slide(layout_entropy(), STACK_ASLR_RANGE, STACK_ASLR_ALIGN),
            mmap_slide: layout_slide(layout_entropy(), MMAP_ASLR_RANGE, MMAP_ASLR_ALIGN),
            tls_slide: layout_slide(layout_entropy(), TLS_ASLR_RANGE, TLS_STRIDE),
            thread_slide: layout_slide(layout_entropy(), THREAD_ASLR_RANGE, STACK_ASLR_ALIGN),
        }
    }

    /// The initial `rsp` page for this process.
    pub fn stack_top(self) -> u64 {
        STACK_TOP - self.stack_slide
    }

    /// First address the anonymous arena may hand out.
    pub fn arena_base(self) -> u64 {
        MMAP_BASE + self.mmap_slide
    }

    /// TLS block for one thread slot. The slide moves the whole window; each
    /// slot also advances by its own stride, so a thread pointer does not
    /// disclose the process-wide base on its own.
    pub fn tls_base(self, slot: usize) -> u64 {
        TLS_WINDOW + self.tls_slide + slot as u64 * TLS_STRIDE
    }

    /// Initial stack pointer for one thread slot.
    pub fn thread_stack_end(self, slot: usize) -> u64 {
        THREAD_STACK_TOP - self.thread_slide - slot as u64 * THREAD_STACK_STRIDE
    }

    pub fn stack_slide(self) -> u64 {
        self.stack_slide
    }

    pub fn tls_slide(self) -> u64 {
        self.tls_slide
    }
}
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
/// Software PTE bit: this private page is copy-on-write shared with a forked
/// address space. It is never a hardware permission bit.
const COW: u64 = 1 << 9;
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
        !(self.write && self.execute)
    }

    pub fn from_bits(bits: u64) -> Option<Self> {
        // x86-64 has no user-accessible write-only page. Treating PROT_WRITE
        // as write-only would build a supervisor PTE that user code faults on
        // forever, so a writable mapping is always readable as well.
        if bits & !7 != 0 {
            return None;
        }
        let read = bits & 1 != 0 || bits & 2 != 0;
        let prot = Self { read, write: bits & 2 != 0, execute: bits & 4 != 0 };
        prot.valid().then_some(prot)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VmaKind {
    Anonymous,
    /// Contents were copied from a file at mapping time. The pages are private
    /// and anonymous from then on; no write-back or coherency is promised.
    File,
    /// A mapping of a regular file through the kernel page cache. `offset_pages`
    /// is the page inside the file that `start` refers to; every mapping of the
    /// same cache identity shares the cache-owned frames.
    SharedFile {
        cache: CacheId,
        offset_pages: u64,
    },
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
    /// False for a mapping whose backing descriptor was opened read-only.
    /// mprotect may remove write access, but never add it to such a mapping.
    write_allowed: bool,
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

/// Why `mremap` could not resize or move a mapping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemapError {
    /// The arguments are malformed, or the range is not exactly one private
    /// dynamic mapping.
    Invalid,
    /// The mapping is shared with another owner and cannot be resized here.
    Shared,
    /// The range cannot grow in place and there is no free range to move to.
    NoSpace,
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

/// References to private physical frames that are mapped by more than one
/// address space after `fork`. The entry disappears when the last mapping is
/// replaced or torn down, at which point the frame is actually freed.
static COW_REFS: SpinLock<BTreeMap<u64, u32>> = SpinLock::new("cow-frames", BTreeMap::new());

fn cow_mark(phys: u64) {
    let mut refs = COW_REFS.lock();
    let count = refs.entry(phys).or_insert(0);
    *count = count.saturating_add(1);
}

/// Drops one COW reference. Returns true when the frame was the last one and
/// may now be returned to the frame allocator.
fn cow_release(phys: u64) -> bool {
    let mut refs = COW_REFS.lock();
    let Some(count) = refs.get_mut(&phys) else { return false };
    *count = count.saturating_sub(1);
    if *count != 0 {
        return false;
    }
    refs.remove(&phys);
    true
}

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
    /// Per-process ASLR offsets for the stack, arena, TLS and thread stacks.
    layout: UserLayout,
    /// Largest number of committed private data frames this space may hold.
    /// `u64::MAX` means no per-process limit. A restricted process receives a
    /// finite quota from its sandbox policy; a commit beyond it fails the same
    /// way physical exhaustion does, so the faulting process dies alone.
    frame_quota: Cell<u64>,
}

fn page_pte(phys: u64, prot: Prot) -> u64 {
    // `PROT_NONE` is present but supervisor-only: the frame and its contents
    // survive an `mprotect`, and any user access still faults.
    phys | PRESENT | if prot.read || prot.write { USER } else { 0 } | if prot.write { WRITE } else { 0 } | if prot.execute { 0 } else { NX }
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
        let layout = UserLayout::random();
        let mut space = Self {
            root: root.start_address().as_u64(),
            tables: UnsafeCell::new(alloc::vec![root]),
            data_frames: Cell::new(0),
            vmas: Vec::new(),
            shared: Vec::new(),
            mmap_next: layout.arena_base(),
            layout,
            frame_quota: Cell::new(u64::MAX),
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

    /// The address layout chosen for this process. Fork keeps it; exec replaces
    /// it with a fresh one.
    pub fn layout(&self) -> UserLayout {
        self.layout
    }

    /// Committed private data frames, excluding page tables.
    pub fn committed_frames(&self) -> u64 {
        self.data_frames.get()
    }

    /// Applies a per-process committed-frame quota; `u64::MAX` removes it.
    pub fn set_frame_quota(&mut self, frames: u64) {
        self.frame_quota.set(frames);
    }

    pub fn frame_quota(&self) -> u64 {
        self.frame_quota.get()
    }

    fn within_quota(&self) -> bool {
        self.data_frames.get() < self.frame_quota.get()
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

    fn is_shared_page(&self, virt: u64) -> bool {
        self.vma_index(virt).is_some_and(|index| matches!(self.vmas[index].kind, VmaKind::Shared { .. } | VmaKind::SharedFile { .. }))
    }

    /// Deep-copies the page-table hierarchy while sharing every private data
    /// frame read-only. Private leaves become COW; shared file/object leaves
    /// remain direct references to their owner's frames.
    pub fn fork_copy(&mut self) -> Result<AddressSpace, &'static str> {
        if !self.shared.is_empty() {
            return Err("process has a shared graphical surface");
        }
        let root_frame = frames::alloc_user_zeroed().ok_or("out of frames")?;
        let root = root_frame.start_address().as_u64();
        // SAFETY: fresh table, kernel half copied from the shared kernel root;
        // no user leaf is reachable until the table is published below.
        unsafe {
            let dst = phys_to_virt(PhysAddr::new(root)).as_mut_ptr::<u64>().add(KERNEL_ENTRIES);
            let src = phys_to_virt(PhysAddr::new(self.root)).as_ptr::<u64>().add(KERNEL_ENTRIES);
            core::ptr::copy_nonoverlapping(src, dst, KERNEL_ENTRIES);
        }
        USER_FRAMES.fetch_add(1, Ordering::Relaxed);
        let mut child = AddressSpace {
            root,
            tables: UnsafeCell::new(alloc::vec![root_frame]),
            data_frames: Cell::new(0),
            vmas: self.vmas.clone(),
            shared: Vec::new(),
            mmap_next: self.mmap_next,
            layout: self.layout,
            frame_quota: Cell::new(self.frame_quota.get()),
        };
        // A shared file/object VMA owns one mapping reference. The child needs
        // its own reference for every cloned VMA. If a retain fails, release
        // only the references this child actually acquired and clear the
        // cloned VMA list: dropping the child with a partial clone would make
        // `detach_shared_vmas` release the parent's references too.
        for (retained, &vma) in child.vmas.iter().enumerate() {
            let kept = match vma.kind {
                VmaKind::SharedFile { cache, .. } => page_cache::retain(cache),
                VmaKind::Shared { object, .. } => shm::retain_mapping(object),
                _ => true,
            };
            if !kept {
                for previous in &child.vmas[..retained] {
                    match previous.kind {
                        VmaKind::SharedFile { cache, .. } => page_cache::release(cache),
                        VmaKind::Shared { object, .. } => shm::release_mapping(object),
                        _ => {}
                    }
                }
                child.vmas.clear();
                child.abandon_tables();
                return Err("shared mapping disappeared during fork");
            }
        }
        let mut private_pages = 0u64;
        for index in 0..KERNEL_ENTRIES {
            // SAFETY: the parent root is a live page table; the index is bounded.
            let value = unsafe { phys_to_virt(PhysAddr::new(self.root)).as_ptr::<u64>().add(index).read() };
            if value & PRESENT == 0 || value & HUGE != 0 {
                continue;
            }
            let Some(table) = frames::alloc_user_zeroed() else {
                child.abandon_tables();
                return Err("out of page-table frames for fork");
            };
            USER_FRAMES.fetch_add(1, Ordering::Relaxed);
            let table_phys = table.start_address().as_u64();
            // SAFETY: the child has not been published; this call exclusively
            // owns its table vector and no reference from it survives.
            unsafe { (&mut *child.tables.get()).push(table) };
            // SAFETY: child root is exclusively owned and index < 256.
            unsafe { phys_to_virt(PhysAddr::new(root)).as_mut_ptr::<u64>().add(index).write(table_phys | (value & !ADDRESS)) };
            if let Err(error) = child.clone_lower(value & ADDRESS, table_phys, 3, (index as u64) << 39, &mut private_pages) {
                child.abandon_tables();
                return Err(error);
            }
        }
        child.data_frames.set(private_pages);
        // Both address spaces now mark the private leaves read-only with the
        // COW software bit. Nothing can run in either space between the table
        // clone and this point: the scheduler lock is held and the child is not
        // yet in the task table.
        // The parent already owns a COW reference for a leaf that was marked by
        // an earlier fork; only the new child needs one in that case. A leaf
        // that is not shared yet needs one for each side.
        self.mark_cow_tree(self.root, false);
        child.mark_cow_tree(child.root, true);
        Ok(child)
    }

    fn clone_lower(
        &mut self,
        parent_table: u64,
        child_table: u64,
        level: u32,
        base: u64,
        private_pages: &mut u64,
    ) -> Result<(), &'static str> {
        for index in 0..512usize {
            // SAFETY: both tables are page-aligned page tables in the direct
            // map; the index is bounded by 512.
            let value = unsafe { phys_to_virt(PhysAddr::new(parent_table)).as_ptr::<u64>().add(index).read() };
            if value & PRESENT == 0 {
                continue;
            }
            // SAFETY: direct-map alias of a live child page table; index < 512.
            let child_entry = unsafe { phys_to_virt(PhysAddr::new(child_table)).as_mut_ptr::<u64>().add(index) };
            if value & HUGE != 0 {
                return Err("user page tables use an unsupported huge page");
            }
            if level > 1 {
                let Some(table) = frames::alloc_user_zeroed() else { return Err("out of page-table frames for fork") };
                USER_FRAMES.fetch_add(1, Ordering::Relaxed);
                let table_phys = table.start_address().as_u64();
                // SAFETY: table tracking is append-only under the scheduler
                // lock; no reference to the vector escapes this call.
                unsafe { (&mut *self.tables.get()).push(table) };
                // SAFETY: child entry is owned by this new address space.
                unsafe { child_entry.write(table_phys | (value & !ADDRESS)) };
                let next_base = base + ((index as u64) << (if level == 3 { 30 } else { 21 }));
                self.clone_lower(value & ADDRESS, table_phys, level - 1, next_base, private_pages)?;
            } else {
                let virt = base + (index as u64) * PAGE;
                if !self.is_shared_page(virt) {
                    *private_pages = private_pages.saturating_add(1);
                }
                // SAFETY: leaf entry of the new address space; frame references
                // are made explicit by the COW marking pass below.
                unsafe { child_entry.write(value) };
            }
        }
        Ok(())
    }

    /// Turns every private leaf in `root` read-only and records COW references.
    /// `new_mapping` is true for the freshly cloned child, whose leaves all need
    /// a reference; the parent already owns one for leaves that were already
    /// COW before this fork. Shared file/object leaves are untouched.
    fn mark_cow_tree(&self, root: u64, new_mapping: bool) {
        let active = Cr3::read().0.start_address().as_u64() == root;
        for index in 0..KERNEL_ENTRIES {
            // SAFETY: live lower-half PML4 entry; bounded index.
            let value = unsafe { phys_to_virt(PhysAddr::new(root)).as_ptr::<u64>().add(index).read() };
            if value & PRESENT != 0 && value & HUGE == 0 {
                self.mark_cow_level(value & ADDRESS, 3, (index as u64) << 39, active, new_mapping);
            }
        }
    }

    fn mark_cow_level(&self, table: u64, level: u32, base: u64, active: bool, new_mapping: bool) {
        for index in 0..512usize {
            // SAFETY: bounded entry of a page table owned by this space.
            let entry = unsafe { phys_to_virt(PhysAddr::new(table)).as_mut_ptr::<u64>().add(index) };
            // SAFETY: entry belongs to a live page table owned by this space.
            let value = unsafe { entry.read() };
            if value & PRESENT == 0 || value & HUGE != 0 {
                continue;
            }
            if level > 1 {
                let next_base = base + ((index as u64) << (if level == 3 { 30 } else { 21 }));
                self.mark_cow_level(value & ADDRESS, level - 1, next_base, active, new_mapping);
            } else {
                let virt = base + (index as u64) * PAGE;
                if self.is_shared_page(virt) {
                    continue;
                }
                let already_cow = value & COW != 0;
                if !already_cow || new_mapping {
                    cow_mark(value & ADDRESS);
                }
                // The parent's already-COW leaf stays exactly as it is; a new
                // child leaf becomes read-only and joins the COW set.
                let updated = if already_cow { value } else { (value & !WRITE) | COW };
                // SAFETY: leaf of this address space, synchronous fork path.
                unsafe { entry.write(updated) };
                if active {
                    x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
                }
            }
        }
    }

    /// Clears the half-built child's leaf entries without freeing shared data
    /// frames, then drops its page tables. Used only on a failed `fork_copy`.
    fn abandon_tables(&mut self) {
        // SAFETY: only a half-built, unpublished child reaches this method; the
        // scheduler lock is held and no other reference to the vector exists.
        let tables = unsafe { &mut *self.tables.get() };
        for (number, table) in tables.iter().enumerate() {
            let entries = phys_to_virt(table.start_address()).as_mut_ptr::<u64>();
            let count = if number == 0 { KERNEL_ENTRIES } else { 512 };
            for index in 0..count {
                // SAFETY: owned table, bounded entry.
                unsafe { entries.add(index).write(0) };
            }
        }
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
        let mut candidate = self.layout.arena_base();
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
        self.insert_vma(Vma { start, end, prot, kind, write_allowed: true, dynamic })?;
        self.mmap_next = end.checked_add(MMAP_GAP).ok_or("range overflow")?;
        Ok(start)
    }

    /// Implements `mmap(MAP_FIXED)` over an anonymous reservation. A JIT
    /// reserves a large PROT_NONE range and then commits or decommits pieces of
    /// it with MAP_FIXED; replacing the exact dynamic subrange is legal, while
    /// touching the program image, stacks or shared objects is refused.
    pub fn remap_fixed_anonymous(&mut self, start: u64, pages: u64, prot: Prot) -> Result<(), &'static str> {
        if pages == 0 || pages > MAX_RESERVE_PAGES || !prot.valid() || start < USER_START || !start.is_multiple_of(PAGE) {
            return Err("invalid user mapping");
        }
        let end = start.checked_add(pages.checked_mul(PAGE).ok_or("range overflow")?).ok_or("range overflow")?;
        if end > USER_END {
            return Err("invalid user mapping");
        }
        if !self.overlaps(start, end) {
            return self.insert_vma(Vma { start, end, prot, kind: VmaKind::Anonymous, write_allowed: true, dynamic: true });
        }
        if !self.covered_dynamic(start, end) {
            return Err("fixed mapping overlaps non-dynamic memory");
        }
        let mut addr = start;
        while addr < end {
            let Some(index) = self.vma_index(addr) else { return Err("fixed mapping has a hole") };
            let vma = self.vmas[index];
            if !matches!(vma.kind, VmaKind::Anonymous) {
                return Err("fixed mapping overlaps a shared mapping");
            }
            addr = vma.end.min(end);
        }
        self.split_at(start)?;
        self.split_at(end)?;
        // Request the barrier before any frame can be returned to the
        // allocator. A timer can otherwise drain the just-freed frame with a
        // stale translation still present on another CPU.
        crate::arch::smp::mark_tlb_dirty();
        self.free_pages(start, pages);
        for vma in &mut self.vmas {
            if vma.start >= start && vma.end <= end {
                vma.prot = prot;
            }
        }
        self.merge_adjacent();
        Ok(())
    }

    /// Resizes a private dynamic mapping (`mremap`). A shrinking mapping keeps
    /// its address; a growing one keeps it too when the range above is free.
    /// Otherwise a movable mapping moves: its committed pages keep their frames
    /// (they are remapped, not copied), so the contents and the protection are
    /// preserved without a user-space copy. Only one anonymous or private-file
    /// VMA can be resized at a time. Shared file and shared-memory mappings are
    /// refused: their pages belong to another owner, and resizing them here
    /// would change what a peer observes. A destination requested with
    /// `MREMAP_FIXED` must be entirely free; this implementation never unmaps
    /// memory it was not asked to resize.
    pub fn mremap(&mut self, start: u64, old_pages: u64, new_pages: u64, may_move: bool, fixed: Option<u64>) -> Result<u64, RemapError> {
        if old_pages == 0 || new_pages == 0 || new_pages > MAX_RESERVE_PAGES || !start.is_multiple_of(PAGE) || start < USER_START {
            return Err(RemapError::Invalid);
        }
        let old_bytes = old_pages.checked_mul(PAGE).ok_or(RemapError::Invalid)?;
        let new_bytes = new_pages.checked_mul(PAGE).ok_or(RemapError::Invalid)?;
        let old_end = start.checked_add(old_bytes).ok_or(RemapError::Invalid)?;
        let new_end = start.checked_add(new_bytes).ok_or(RemapError::NoSpace)?;
        if old_end > USER_END || new_end > USER_END || !self.covered_dynamic(start, old_end) {
            return Err(RemapError::Invalid);
        }
        // The range must be exactly one mapping: a run of differently protected
        // VMAs is not one object, and resizing it would silently pick a
        // protection for the new pages.
        self.split_at(start).map_err(|_| RemapError::NoSpace)?;
        self.split_at(old_end).map_err(|_| RemapError::NoSpace)?;
        let Some(index) = self.vma_index(start) else { return Err(RemapError::Invalid) };
        let vma = self.vmas[index];
        if vma.end != old_end {
            return Err(RemapError::Invalid);
        }
        if matches!(vma.kind, VmaKind::Shared { .. } | VmaKind::SharedFile { .. }) {
            return Err(RemapError::Shared);
        }
        // A fixed destination always moves, even when the size shrinks: that is
        // what asking for an address means.
        if fixed.is_none() && new_pages <= old_pages {
            if new_pages < old_pages {
                crate::arch::smp::mark_tlb_dirty();
                self.free_pages(new_end, old_pages - new_pages);
                self.vmas[index].end = new_end;
                self.merge_adjacent();
            }
            return Ok(start);
        }
        // Grow in place when nothing occupies the new tail. The mapping keeps
        // its identity, so pointers into it stay valid.
        if fixed.is_none() && !self.overlaps(old_end, new_end) {
            self.vmas[index].end = new_end;
            self.merge_adjacent();
            return Ok(start);
        }
        if !may_move {
            return Err(RemapError::NoSpace);
        }
        let destination = match fixed {
            Some(addr) => {
                if addr < USER_START || !addr.is_multiple_of(PAGE) || addr.checked_add(new_bytes).is_none_or(|end| end > USER_END) {
                    return Err(RemapError::Invalid);
                }
                // The destination must be free. Refusing an overlap, including
                // one with the old range itself, keeps an mremap from ever
                // unmapping somebody else's memory as a side effect.
                if self.overlaps(addr, addr + new_bytes) {
                    return Err(RemapError::NoSpace);
                }
                addr
            }
            None => self.arena_start(new_pages).map_err(|_| RemapError::NoSpace)?,
        };
        // Reserve the destination before touching any page table. A failure
        // here leaves the original mapping exactly as it was.
        if self.insert_vma(Vma { start: destination, end: destination + new_bytes, ..vma }).is_err() {
            return Err(RemapError::NoSpace);
        }
        // Moving a leaf changes the old and new translations. Publish the
        // barrier before the first PTE write so a timer cannot miss the change
        // if a pending signal forces the syscall to reschedule instead of
        // taking the synchronous post-syscall barrier.
        crate::arch::smp::mark_tlb_dirty();
        let active = Cr3::read().0.start_address().as_u64() == self.root;
        let mut moved = 0u64;
        let mut failed = false;
        // A fixed move may also shrink. Only the pages that fit in the new
        // length belong at the destination; moving the old tail would install
        // PTEs past the destination VMA and leave hidden user pages behind.
        let move_pages = old_pages.min(new_pages);
        for offset in 0..move_pages {
            let from = start + offset * PAGE;
            let to = destination + offset * PAGE;
            let Some(source) = Self::existing_leaf(self.root, from) else { continue };
            // SAFETY: the source leaf belongs to this space; the destination
            // VMA was just reserved for this call.
            let value = unsafe { source.read() };
            if value & PRESENT == 0 {
                continue;
            }
            let target = match self.leaf(to) {
                Ok(target) => target,
                Err(_) => {
                    failed = true;
                    break;
                }
            };
            // SAFETY: both leaves belong to this space. Only the address
            // changes; the frame, its flags and a COW software bit move with it.
            unsafe {
                target.write(value);
                source.write(0);
            }
            moved = offset + 1;
            if active {
                x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(from));
                x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(to));
            }
        }
        if failed {
            // A page-table frame could not be allocated half-way through. Put
            // every page already moved back and drop the destination, so the
            // caller's mapping is unchanged.
            for offset in 0..moved {
                let from = start + offset * PAGE;
                let to = destination + offset * PAGE;
                if let (Some(source), Some(target)) = (Self::existing_leaf(self.root, from), Self::existing_leaf(self.root, to)) {
                    // SAFETY: both leaves belong to this space and this call
                    // installed the frame in the destination.
                    unsafe {
                        let value = target.read();
                        if value & PRESENT != 0 {
                            target.write(0);
                            source.write(value);
                        }
                    }
                }
                if active {
                    x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(from));
                    x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(to));
                }
            }
            self.vmas.retain(|other| !(other.start == destination && other.end == destination + new_bytes));
            return Err(RemapError::NoSpace);
        }
        // The unmoved source tail is still covered by the source VMA, so
        // free_pages can classify it before that VMA is removed.
        if new_pages < old_pages {
            self.free_pages(new_end, old_pages - new_pages);
        }
        // The range was split to exactly [start, old_end) above.
        self.vmas.retain(|other| !(other.start == start && other.end == old_end));
        self.merge_adjacent();
        Ok(destination)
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
        writable: bool,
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
        if let Err(error) = self.insert_vma(Vma {
            start,
            end,
            prot,
            kind: VmaKind::Shared { object, offset_pages },
            write_allowed: writable,
            dynamic: true,
        }) {
            shm::release_mapping(object);
            return Err(error);
        }
        if fixed.is_none() {
            self.mmap_next = end.checked_add(MMAP_GAP).ok_or("range overflow")?;
        }
        Ok(start)
    }

    /// Reserves a regular file mapping backed by the page cache. Retains the
    /// cache identity for the lifetime of this VMA; mappings beyond the current
    /// EOF are backed by zero pages in the cache and are not written back until
    /// the file grows.
    pub fn map_shared_file(
        &mut self,
        pages: u64,
        prot: Prot,
        cache: CacheId,
        offset_pages: u64,
        fixed: Option<u64>,
        writable: bool,
    ) -> Result<u64, &'static str> {
        if pages == 0 || pages > MAX_RESERVE_PAGES || !prot.valid() || !page_cache::retain(cache) {
            return Err("invalid file mapping");
        }
        let end_page = offset_pages.checked_add(pages).ok_or("range overflow")?;
        let wanted = usize::try_from(end_page).map_err(|_| "file mapping is too large")?;
        if !page_cache::extend(cache, wanted) {
            page_cache::release(cache);
            return Err("out of page-cache frames");
        }
        let bytes = pages.checked_mul(PAGE).ok_or("range overflow")?;
        let start = match fixed {
            Some(start) => {
                if start < USER_START || !start.is_multiple_of(PAGE) {
                    page_cache::release(cache);
                    return Err("invalid file mapping");
                }
                start
            }
            None => match self.arena_start(pages) {
                Ok(start) => start,
                Err(error) => {
                    page_cache::release(cache);
                    return Err(error);
                }
            },
        };
        let end = start.checked_add(bytes).ok_or("range overflow")?;
        if end > USER_END || self.overlaps(start, end) {
            page_cache::release(cache);
            return Err("user address space exhausted");
        }
        if let Err(error) = self.insert_vma(Vma {
            start,
            end,
            prot,
            kind: VmaKind::SharedFile { cache, offset_pages },
            write_allowed: writable,
            dynamic: true,
        }) {
            page_cache::release(cache);
            return Err(error);
        }
        if fixed.is_none() {
            self.mmap_next = end.checked_add(MMAP_GAP).ok_or("range overflow")?;
        }
        Ok(start)
    }

    /// Returns the page-cache identities and file offsets covered by a shared
    /// regular-file mapping range. Used by MSYNC; a gap or private mapping is
    /// an error, never a partial sync.
    pub fn shared_file_ranges(&self, start: u64, pages: u64) -> Result<Vec<(CacheId, usize, usize)>, &'static str> {
        if pages == 0 || !start.is_multiple_of(PAGE) {
            return Err("invalid sync range");
        }
        let end = start.checked_add(pages.checked_mul(PAGE).ok_or("range overflow")?).ok_or("range overflow")?;
        if end > USER_END {
            return Err("invalid sync range");
        }
        let mut ranges = Vec::new();
        let mut addr = start;
        while addr < end {
            let Some(index) = self.vma_index(addr) else { return Err("sync range is not mapped") };
            let vma = self.vmas[index];
            let VmaKind::SharedFile { cache, offset_pages } = vma.kind else {
                return Err("sync range is not a shared file mapping");
            };
            let segment_end = vma.end.min(end);
            let first = usize::try_from(offset_pages + (addr - vma.start) / PAGE).map_err(|_| "file offset is too large")?;
            let count = usize::try_from((segment_end - addr) / PAGE).map_err(|_| "range is too large")?;
            if count == 0 {
                return Err("invalid sync range");
            }
            ranges.push((cache, first, count));
            addr = segment_end;
        }
        Ok(ranges)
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
        self.insert_vma(Vma { start, end, prot, kind: VmaKind::Anonymous, write_allowed: true, dynamic: false })
    }

    fn commit_page(&self, virt: u64, prot: Prot) -> Result<u64, &'static str> {
        let entry = self.leaf(virt)?;
        // SAFETY: synchronous user-system-call or fault context, under the
        // scheduler lock; no user code runs while the entry changes.
        let value = unsafe { entry.read() };
        if value & PRESENT != 0 {
            return Ok(value & ADDRESS);
        }
        // The process's own quota is checked before the global allocator: a
        // content process must not take the whole machine down with it.
        if !self.within_quota() {
            return Err("process memory quota exhausted");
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

    /// Replaces a COW leaf with a private copy of its frame. The old frame is
    /// returned to the allocator only when the last address space releases it.
    fn cow_copy(&self, virt: u64, entry: *mut u64, old: u64, prot: Prot) -> Result<u64, &'static str> {
        if !self.within_quota() {
            return Err("process memory quota exhausted");
        }
        let frame = frames::alloc_user_zeroed().ok_or("out of user frames")?;
        let phys = frame.start_address().as_u64();
        let old_phys = old & ADDRESS;
        // SAFETY: both frames are physical pages covered by the direct map. The
        // old frame is held alive by this mapping's COW reference.
        unsafe {
            let src = phys_to_virt(PhysAddr::new(old_phys)).as_ptr::<u8>();
            let dst = phys_to_virt(PhysAddr::new(phys)).as_mut_ptr::<u8>();
            core::ptr::copy_nonoverlapping(src, dst, PAGE as usize);
        }
        // SAFETY: owned leaf, synchronous fault/copy path under the scheduler
        // lock. The new frame is reachable only through this leaf.
        unsafe { entry.write(page_pte(phys, prot)) };
        USER_FRAMES.fetch_add(1, Ordering::Relaxed);
        // The old COW frame may still be cached on another CPU (or on this one)
        // until the replaced leaf is flushed. Publish the barrier before the
        // last reference can return the frame to the allocator.
        crate::arch::smp::mark_tlb_dirty();
        x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
        if cow_release(old_phys) {
            // SAFETY: the last COW reference is gone and the leaf no longer
            // points at this frame.
            unsafe { frames::free(PhysFrame::containing_address(PhysAddr::new(old_phys))) };
            USER_FRAMES.fetch_sub(1, Ordering::Relaxed);
        }
        Ok(phys)
    }

    /// Installs one page of a regular file's page-cache frame at `virt`.
    fn map_cached_page(&self, virt: u64, cache: CacheId, file_page: u64, prot: Prot) -> Result<u64, SharedPageError> {
        let page = usize::try_from(file_page).map_err(|_| SharedPageError::Unavailable)?;
        let phys = page_cache::frame(cache, page).ok_or(SharedPageError::Unavailable)?;
        let entry = self.leaf(virt).map_err(|_| SharedPageError::OutOfMemory)?;
        // SAFETY: synchronous system-call or fault context under the scheduler
        // lock; only this space mutates its own leaf entries.
        let value = unsafe { entry.read() };
        if value & PRESENT != 0 {
            return Ok(value & ADDRESS);
        }
        // SAFETY: owned leaf, a cache-owned frame kept alive by this mapping.
        unsafe { entry.write(page_pte(phys, prot)) };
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
                crate::arch::smp::mark_tlb_dirty();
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
            // A file-backed mapping is still private committed memory and must
            // obey the same sandbox frame quota as an anonymous mapping. A
            // failed allocation rolls back the whole mapping, not just the
            // current page, so a failed mmap cannot leak a VMA or frames.
            if !self.within_quota() {
                crate::arch::smp::mark_tlb_dirty();
                self.free_pages(start, index);
                self.data_frames.set(before);
                self.vmas.retain(|vma| vma.start != start);
                return Err("process memory quota exhausted");
            }
            let virt = start + index * PAGE;
            let frame = match frames::alloc_user_zeroed() {
                Some(frame) => frame,
                None => {
                    crate::arch::smp::mark_tlb_dirty();
                    self.free_pages(start, index);
                    self.data_frames.set(before);
                    self.vmas.retain(|vma| vma.start != start);
                    return Err("out of user frames");
                }
            };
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
                    crate::arch::smp::mark_tlb_dirty();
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
        // Every caller that can return a frame must publish the epoch first;
        // doing it here also protects future callers. The timer turns this into
        // a full barrier before the deferred queue can be drained.
        crate::arch::smp::mark_tlb_dirty();
        let active = Cr3::read().0.start_address().as_u64() == self.root;
        for index in 0..pages {
            let virt = start + index * PAGE;
            if let Some(entry) = Self::existing_leaf(self.root, virt) {
                // SAFETY: entry belongs to this space; the caller owns the range.
                let value = unsafe { entry.read() };
                if value & PRESENT != 0 {
                    let shared_page = self.is_shared_page(virt);
                    // SAFETY: synchronous teardown, user code cannot run.
                    unsafe { entry.write(0) };
                    if !shared_page {
                        let phys = value & ADDRESS;
                        // SAFETY: a private frame this space installed. A COW
                        // frame is freed only when no other fork holds it.
                        let last = if value & COW != 0 {
                            let last = cow_release(phys);
                            if last {
                                // SAFETY: this was the last COW reference and the
                                // leaf no longer points at the frame. Return the
                                // frame instead of only adjusting accounting.
                                unsafe { frames::free(PhysFrame::containing_address(PhysAddr::new(phys))) };
                            }
                            last
                        } else {
                            // SAFETY: this space owns the non-COW private frame
                            // and has just removed the only PTE that referenced it.
                            unsafe { frames::free(PhysFrame::containing_address(PhysAddr::new(phys))) };
                            true
                        };
                        if last {
                            USER_FRAMES.fetch_sub(1, Ordering::Relaxed);
                        }
                        self.data_frames.set(self.data_frames.get().saturating_sub(1));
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
        // A present COW leaf accepts a write by replacing the shared frame. A
        // present leaf for any other reason is a real protection violation.
        if present {
            if write && vma.prot.write {
                let cow = Self::existing_leaf(self.root, virt)
                    .map(|entry| {
                        // SAFETY: leaf of this live address space; synchronous fault path.
                        unsafe { (entry, entry.read()) }
                    })
                    .filter(|(_, value)| value & PRESENT != 0 && value & COW != 0);
                if let Some((entry, value)) = cow {
                    return match self.cow_copy(virt, entry, value, vma.prot) {
                        Ok(_) => FaultOutcome::Resolved,
                        Err(_) => FaultOutcome::OutOfMemory,
                    };
                }
            }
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
            VmaKind::SharedFile { cache, offset_pages } => {
                let page_offset = (virt - vma.start) / PAGE;
                let Some(file_page) = offset_pages.checked_add(page_offset) else { return FaultOutcome::Invalid };
                match self.map_cached_page(virt, cache, file_page, vma.prot) {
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
        self.protect_range(start, pages, prot, true)
    }

    /// Changes the protection of a loader-owned range. The ELF loader reserves
    /// image segments with `reserve_at`, which marks them non-dynamic so user
    /// `mprotect` cannot rewrite executable text; RELRO still has to be applied
    /// by the same kernel, after it has written the relocations.
    pub fn protect_static(&mut self, start: u64, pages: u64, prot: Prot) -> Result<(), &'static str> {
        self.protect_range(start, pages, prot, false)
    }

    fn protect_range(&mut self, start: u64, pages: u64, prot: Prot, require_dynamic: bool) -> Result<(), &'static str> {
        if !prot.valid() {
            return Err("write and execute together are refused");
        }
        let end = start.checked_add(pages.checked_mul(PAGE).ok_or("range overflow")?).ok_or("range overflow")?;
        let covered = if require_dynamic { self.covered_dynamic(start, end) } else { self.covered(start, end) };
        if pages == 0 || !start.is_multiple_of(PAGE) || !covered {
            return Err("range is not mapped");
        }
        if prot.write {
            let mut addr = start;
            while addr < end {
                let Some(index) = self.vma_index(addr) else { return Err("range is not mapped") };
                let vma = self.vmas[index];
                if !vma.write_allowed {
                    return Err("read-only shared mapping");
                }
                addr = vma.end.min(end);
            }
        }
        if prot.execute {
            // `mmap` refuses PROT_EXEC for shared-memory objects and for shared
            // regular-file mappings; allowing a later mprotect to add it would
            // let a peer-writable page become executable and bypass W^X.
            let mut addr = start;
            while addr < end {
                let Some(index) = self.vma_index(addr) else { return Err("range is not mapped") };
                let vma = self.vmas[index];
                if matches!(vma.kind, VmaKind::Shared { .. } | VmaKind::SharedFile { .. }) {
                    return Err("shared mapping cannot be executable");
                }
                addr = vma.end.min(end);
            }
        }
        // Split before touching any PTE. A refused split must leave both the
        // page tables and the VMA list exactly as they were.
        self.split_at(start)?;
        self.split_at(end)?;
        let root = self.root;
        let active = Cr3::read().0.start_address().as_u64() == root;
        for index in 0..pages {
            let virt = start + index * PAGE;
            if let Some(entry) = Self::existing_leaf(root, virt) {
                // SAFETY: leaf of a page this space owns; synchronous syscall.
                let value = unsafe { entry.read() };
                if value & PRESENT != 0 {
                    let mut updated = page_pte(value & ADDRESS, prot);
                    if value & COW != 0 {
                        // A COW page stays read-only until a write fault has
                        // made a private copy, even if mprotect adds write.
                        updated = (updated & !WRITE) | COW;
                    }
                    // SAFETY: as above; only the flags change, the frame is the same.
                    unsafe { entry.write(updated) };
                    if active {
                        x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
                    }
                }
            }
        }
        for vma in &mut self.vmas {
            if vma.start >= start && vma.end <= end {
                vma.prot = prot;
            }
        }
        // The calling CPU was flushed above; every other CPU must drop its
        // stale executable/writable translation before it can reuse it.
        crate::arch::smp::mark_tlb_dirty();
        self.merge_adjacent();
        Ok(())
    }

    /// Discards the committed private pages of a dynamic mapping while keeping
    /// the reservation (`MADV_DONTNEED`). The next access faults in a fresh
    /// zeroed page, so this returns memory to the allocator without changing the
    /// address range a JIT or allocator reserved. Shared mappings are refused:
    /// their pages belong to another owner, and discarding them would change what
    /// a peer observes.
    pub fn discard(&mut self, start: u64, pages: u64) -> Result<(), &'static str> {
        let end = start.checked_add(pages.checked_mul(PAGE).ok_or("range overflow")?).ok_or("range overflow")?;
        if pages == 0 || !start.is_multiple_of(PAGE) || !self.covered_dynamic(start, end) {
            return Err("range is not mapped");
        }
        let mut addr = start;
        while addr < end {
            let Some(index) = self.vma_index(addr) else { return Err("range is not mapped") };
            let vma = self.vmas[index];
            if matches!(vma.kind, VmaKind::Shared { .. } | VmaKind::SharedFile { .. }) {
                return Err("shared mapping cannot be discarded");
            }
            addr = vma.end.min(end);
        }
        // Only the leaves are cleared: the VMA keeps the range reserved with its
        // protection, so the next touch commits a fresh zeroed page. Publish the
        // dirty epoch before freeing so reclamation cannot run without a barrier.
        crate::arch::smp::mark_tlb_dirty();
        self.free_pages(start, pages);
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
        self.split_at(start)?;
        self.split_at(end)?;
        let mut released: Vec<ShmId> = Vec::new();
        let mut released_files: Vec<CacheId> = Vec::new();
        for vma in &self.vmas {
            if vma.start < start || vma.end > end {
                continue;
            }
            match vma.kind {
                VmaKind::Shared { object, .. } => released.push(object),
                VmaKind::SharedFile { cache, .. } => released_files.push(cache),
                _ => {}
            }
        }
        crate::arch::smp::mark_tlb_dirty();
        self.free_pages(start, pages);
        self.vmas.retain(|vma| !(vma.start >= start && vma.end <= end));
        for object in released {
            shm::release_mapping(object);
        }
        for cache in released_files {
            page_cache::release(cache);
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

    fn split_at(&mut self, addr: u64) -> Result<(), &'static str> {
        let Some(index) = self.vmas.iter().position(|vma| vma.start < addr && addr < vma.end) else { return Ok(()) };
        // Every split adds one record. Without this check a process could
        // grow the kernel's per-process VMA vector without bound by calling
        // mprotect at a new address each time.
        if self.vmas.len() >= MAX_VMAS {
            return Err("too many memory mappings");
        }
        let vma = self.vmas[index];
        let mut right = vma;
        right.start = addr;
        match &mut right.kind {
            VmaKind::Shared { object, offset_pages } => {
                *offset_pages += (addr - vma.start) / PAGE;
                // The right half becomes an independently releasable mapping.
                let _ = shm::retain_mapping(*object);
            }
            VmaKind::SharedFile { cache, offset_pages } => {
                *offset_pages += (addr - vma.start) / PAGE;
                let _ = page_cache::retain(*cache);
            }
            _ => {}
        }
        self.vmas[index].end = addr;
        self.vmas.insert(index + 1, right);
        Ok(())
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
                (VmaKind::SharedFile { cache: a, offset_pages: first }, VmaKind::SharedFile { cache: b, offset_pages: second }) => {
                    a == b && first.checked_add((right.start - left.start) / PAGE) == Some(second)
                }
                (a, b) => a == b,
            };
            if left.end == right.start
                && left.prot == right.prot
                && same_shared_span
                && left.dynamic == right.dynamic
                && left.write_allowed == right.write_allowed
            {
                match left.kind {
                    VmaKind::Shared { object, .. } => {
                        // Two adjacent mappings become one: only one reference is
                        // needed afterwards.
                        shm::release_mapping(object);
                    }
                    VmaKind::SharedFile { cache, .. } => page_cache::release(cache),
                    _ => {}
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

    /// Resolves one page for a debugger read or write without committing a lazy
    /// page and without changing its protection. `execute` selects the stricter
    /// rule used for software breakpoints: the page must belong to an executable
    /// VMA. Every page reached here is present and marked user, so the tracer can
    /// never name a kernel address.
    fn debug_page(&self, page: u64, execute: bool) -> Result<u64, &'static str> {
        if page < USER_START || page >= USER_END {
            return Err("debug address is outside user space");
        }
        let index = self.vma_index(page).ok_or("debug address is not mapped")?;
        let vma = self.vmas[index];
        if !vma.prot.read || execute && !vma.prot.execute {
            return Err("debug address is not accessible");
        }
        let entry = Self::existing_leaf(self.root, page).ok_or("debug address is not present")?;
        // SAFETY: the entry belongs to this live address space.
        let value = unsafe { entry.read() };
        if value & PRESENT == 0 || value & USER == 0 {
            return Err("debug address is not present");
        }
        Ok(value & ADDRESS)
    }

    /// Copies memory out of another process for its authorized tracer. Lazy
    /// pages are refused rather than committed: inspection must not change the
    /// target's memory map as a side effect.
    pub fn debug_peek(&self, addr: u64, out: &mut [u8]) -> Result<(), &'static str> {
        let Some(end) = addr.checked_add(out.len() as u64) else { return Err("debug range overflow") };
        if out.is_empty() {
            return Ok(());
        }
        if addr < USER_START || end > USER_END {
            return Err("debug range is outside user space");
        }
        let mut at = addr;
        let mut written = 0usize;
        while at < end {
            let page = at & !(PAGE - 1);
            let offset = at - page;
            let phys = self.debug_page(page, false)?;
            let take = out.len().min((PAGE - offset) as usize);
            // SAFETY: the frame is present, owned by this address space and
            // aliased through the direct map; the complete range was checked.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    phys_to_virt(PhysAddr::new(phys + offset)).as_ptr::<u8>(),
                    out[written..].as_mut_ptr(),
                    take,
                );
            }
            at += take as u64;
            written += take;
        }
        Ok(())
    }

    /// Writes debugger bytes into executable pages without making them writable
    /// to the target. This exists only for a software breakpoint: the kernel
    /// validates the whole range, confirms each page is present and executable,
    /// and copies through the direct map. No page table permission changes.
    pub fn debug_patch_code(&mut self, addr: u64, data: &[u8]) -> Result<(), &'static str> {
        let Some(end) = addr.checked_add(data.len() as u64) else { return Err("debug range overflow") };
        if data.is_empty() {
            return Ok(());
        }
        if addr < USER_START || end > USER_END {
            return Err("debug range is outside user space");
        }
        // Validate every page before writing a byte, so a refused range cannot
        // leave a half-installed instruction.
        let mut check = addr & !(PAGE - 1);
        while check < end {
            self.debug_page(check, true)?;
            check += PAGE;
        }
        let mut at = addr;
        let mut written = 0usize;
        while at < end {
            let page = at & !(PAGE - 1);
            let offset = at - page;
            let phys = self.debug_page(page, true)?;
            let take = data.len().min((PAGE - offset) as usize);
            // SAFETY: the frame is present, owned by this address space, and
            // the whole range was validated as executable. The target cannot run
            // concurrently with this call: the scheduler lock is held and a
            // traced child is stopped.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    data[written..].as_ptr(),
                    phys_to_virt(PhysAddr::new(phys + offset)).as_mut_ptr::<u8>(),
                    take,
                );
            }
            at += take as u64;
            written += take;
        }
        crate::arch::smp::mark_tlb_dirty();
        Ok(())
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
                if write && value & COW != 0 {
                    return self.cow_copy(page, entry, value, prot);
                }
                if value & USER == 0 || write && value & WRITE == 0 {
                    return Err("invalid user buffer");
                }
                return Ok(value & ADDRESS);
            }
        }
        match vma.kind {
            VmaKind::Shared { object, offset_pages } => {
                let object_page = offset_pages.checked_add((page - vma.start) / PAGE).ok_or("invalid user buffer")?;
                return self.map_shared_page(page, object, object_page, prot).map_err(shared_page_text);
            }
            VmaKind::SharedFile { cache, offset_pages } => {
                let file_page = offset_pages.checked_add((page - vma.start) / PAGE).ok_or("invalid user buffer")?;
                return self.map_cached_page(page, cache, file_page, prot).map_err(shared_page_text);
            }
            _ => {}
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

    /// Loader-only write into mapped image pages, ignoring the VMA's final
    /// write permission. The pages were materialized eagerly by `map` and no
    /// user code has run in this space yet. Returns false when the range is not
    /// backed by present image pages; the caller turns that into `ENOEXEC`
    /// rather than a kernel panic.
    pub fn patch_image(&self, addr: u64, data: &[u8]) -> bool {
        if !self.validate(addr, data.len(), false) {
            return false;
        }
        let mut address = addr;
        let mut rest = data;
        while !rest.is_empty() {
            let page = address & !(PAGE - 1);
            let offset = address - page;
            let Some(entry) = Self::existing_leaf(self.root, page) else { return false };
            // SAFETY: the entry belongs to this space and is present; the loader
            // owns the segment until the process starts.
            let value = unsafe { entry.read() };
            if value & PRESENT == 0 || value & USER == 0 {
                return false;
            }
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
        true
    }

    pub fn load_segment(&self, addr: u64, data: &[u8]) {
        assert!(self.patch_image(addr, data), "loader segment is not mapped");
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
        let active = Cr3::read().0.start_address().as_u64() == self.root;
        for index in 0..pages {
            let virt = start + index as u64 * PAGE;
            match self.leaf(virt) {
                Ok(entry) => {
                    // SAFETY: an entry of this space's own tables for a page no
                    // other mapping uses; the frame belongs to the run, which this
                    // function holds a reference to.
                    unsafe { entry.write((base + index as u64 * PAGE) | PRESENT | USER | WRITE | NX) };
                    // A surface can be unmapped and remapped at the same fixed
                    // slot after a resize. The old translation may still be in
                    // this CPU's TLB; a new user-visible mapping must never
                    // inherit it.
                    if active {
                        x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
                    }
                }
                Err(_) => {
                    for done in 0..index {
                        let virt = start + done as u64 * PAGE;
                        if let Some(entry) = Self::existing_leaf(self.root, virt) {
                            // SAFETY: undoing entries written above; no user
                            // store can rely on them after the failed call.
                            unsafe { entry.write(0) };
                            if active {
                                x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
                            }
                        }
                    }
                    crate::arch::smp::mark_tlb_dirty();
                    shared::release(run);
                    return Err(SharedMapError::OutOfMemory);
                }
            }
        }
        self.shared.push(SharedMapping { start, pages, run });
        // The window server maps a surface on behalf of a client that may have
        // executed on another CPU. Make the fixed-slot replacement a global
        // barrier, not just a local flush.
        crate::arch::smp::mark_tlb_dirty();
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
        // A process can have executed on another CPU before its window was
        // detached. Do not leave that CPU with a translation to a released
        // surface frame.
        crate::arch::smp::mark_tlb_dirty();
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
        // Shared object/file frames can become free when the last mapping
        // reference is dropped below. Publish the barrier before that release
        // so a timer cannot reclaim them without invalidating other CPUs.
        crate::arch::smp::mark_tlb_dirty();
        let vmas = core::mem::take(&mut self.vmas);
        for vma in vmas {
            if matches!(vma.kind, VmaKind::Shared { .. } | VmaKind::SharedFile { .. }) {
                let mut virt = vma.start;
                while virt < vma.end {
                    if let Some(entry) = Self::existing_leaf(self.root, virt) {
                        // SAFETY: a leaf of this space; the frames stay alive in
                        // the object/cache and are not freed here.
                        unsafe { entry.write(0) };
                        if active {
                            x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
                        }
                    }
                    virt += PAGE;
                }
                match vma.kind {
                    VmaKind::Shared { object, .. } => shm::release_mapping(object),
                    VmaKind::SharedFile { cache, .. } => page_cache::release(cache),
                    _ => {}
                }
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
                // SAFETY: shared mappings were detached before this walk. A
                // private COW frame is freed after the last fork drops it.
                let last = if value & COW != 0 {
                    let last = cow_release(phys);
                    if last {
                        // SAFETY: the last COW reference is gone and the leaf
                        // was detached from this dying address space. Return
                        // the frame that the reference had been keeping alive.
                        unsafe { frames::free(PhysFrame::containing_address(PhysAddr::new(phys))) };
                    }
                    last
                } else {
                    // SAFETY: the leaf was detached from this dying space and
                    // no other mapping references the private frame.
                    unsafe { frames::free(PhysFrame::containing_address(PhysAddr::new(phys))) };
                    true
                };
                if last {
                    USER_FRAMES.fetch_sub(1, Ordering::Relaxed);
                }
            }
        }
    }
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        assert_ne!(Cr3::read().0.start_address().as_u64(), self.root, "freeing active address space");
        // Every frame released while dropping this dead space must be deferred
        // behind a TLB barrier: another CPU may still hold a translation to it.
        crate::arch::smp::mark_tlb_dirty();
        // Detach shared mappings first: their frames belong to the object or
        // run, not to this space, and must not be freed by the walk below.
        self.detach_shared_vmas();
        self.release_all_shared();
        self.release_user_frames();
        // SAFETY: `tables` is an `UnsafeCell` owned by this space and no other
        // reference to it is alive during teardown; the scheduler lock excludes
        // another mapping operation on this address space.
        let tables = unsafe { &mut *self.tables.get() };
        // Data frames (including COW shares) are accounted for one at a time
        // in `release_user_frames`; only page tables remain here.
        USER_FRAMES.fetch_sub(tables.len() as u64, Ordering::Relaxed);
        for &table in tables.iter().rev() {
            // SAFETY: all user mappings are dead; kernel half not owned/freed.
            unsafe { frames::free(table) };
        }
    }
}
