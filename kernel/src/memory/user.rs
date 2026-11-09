//! Owned lower-half mappings. Kernel-half tables are shared, supervisor-only.
//! No user buffer is ever dereferenced directly: copies use owned physical pages.

use super::shared::{self, RunId};
use super::{frames, phys_to_virt};
use alloc::vec::Vec;
use core::sync::atomic::Ordering;
use x86_64::PhysAddr;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::PhysFrame;

const PAGE: u64 = 4096;
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
pub const USER_END: u64 = 0x8000_0000;
pub const STACK_TOP: u64 = 0x7fff_0000;
const PRESENT: u64 = 1;
const WRITE: u64 = 2;
const USER: u64 = 4;
const NX: u64 = 1 << 63;

struct Mapping {
    virt: u64,
    phys: u64,
    writable: bool,
    executable: bool,
    /// False for a `PROT_NONE` page: the frame is still owned, but the page-table
    /// entry is not present, so any access faults, and the kernel refuses user
    /// buffers that touch it.
    accessible: bool,
}

/// Frames owned by every Ring 3 address space (data pages and page tables).
static USER_FRAMES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Total frames held by user address spaces right now.
pub fn user_frames() -> u64 {
    USER_FRAMES.load(core::sync::atomic::Ordering::Relaxed)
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

/// A shared run mapped into this space. The space holds one reference to it.
struct SharedMapping {
    start: u64,
    pages: usize,
    run: RunId,
}

pub struct AddressSpace {
    root: u64,
    tables: Vec<PhysFrame>,
    /// Sorted by virtual address between public operations. Binary lookup
    /// bounds per-page pointer-validation cost for large game allocations.
    pages: Vec<Mapping>,
    /// Shared surfaces. Their frames are not owned by this space, and ordinary
    /// system calls do not treat them as user memory (they are not in `pages`).
    shared: Vec<SharedMapping>,
}

impl AddressSpace {
    pub fn new(kernel_root: u64) -> Result<Self, &'static str> {
        let root = frames::alloc_user_zeroed().ok_or("out of frames")?;
        // SAFETY: new exclusively owned table, shared kernel-half entries stay
        // supervisor-only and live for the entire kernel lifetime.
        unsafe {
            let dst = phys_to_virt(root.start_address()).as_mut_ptr::<u64>().add(256);
            let src = phys_to_virt(PhysAddr::new(kernel_root)).as_ptr::<u64>().add(256);
            core::ptr::copy_nonoverlapping(src, dst, 256);
        }
        USER_FRAMES.fetch_add(1, Ordering::Relaxed);
        Ok(Self { root: root.start_address().as_u64(), tables: alloc::vec![root], pages: Vec::new(), shared: Vec::new() })
    }

    pub fn root(&self) -> u64 {
        self.root
    }
    pub fn frame_count(&self) -> usize {
        self.tables.len() + self.pages.len()
    }

    fn leaf(&mut self, virt: u64) -> Result<*mut u64, &'static str> {
        let mut table = self.root;
        for level in (1..=3).rev() {
            let index = ((virt >> (12 + level * 9)) & 511) as usize;
            // SAFETY: owned page-table frame and index in 0..512.
            let entry = unsafe { phys_to_virt(PhysAddr::new(table)).as_mut_ptr::<u64>().add(index) };
            // SAFETY: exclusive access to this address space, interrupts masked.
            let mut value = unsafe { entry.read() };
            if value & PRESENT == 0 {
                let frame = frames::alloc_user_zeroed().ok_or("out of page-table frames")?;
                self.tables.push(frame);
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

    /// Finds a leaf in existing tables without allocating or borrowing the
    /// mapping vector. Only called for a private mapping owned by this space.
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
            table = value & ADDRESS;
        }
        // SAFETY: the walk found a present leaf table owned by this space.
        Some(unsafe { phys_to_virt(PhysAddr::new(table)).as_mut_ptr::<u64>().add(((virt >> 12) & 511) as usize) })
    }

    fn mapping(&self, page: u64) -> Option<&Mapping> {
        self.pages.binary_search_by_key(&page, |mapping| mapping.virt).ok().map(|index| &self.pages[index])
    }

    pub fn map(&mut self, start: u64, count: u64, writable: bool, executable: bool) -> Result<(), &'static str> {
        let end = start.checked_add(count.checked_mul(PAGE).ok_or("range overflow")?).ok_or("range overflow")?;
        if count == 0 || count > 4096 || start < PAGE || !start.is_multiple_of(PAGE) || end > USER_END || writable && executable {
            return Err("invalid user mapping");
        }
        if self.pages.iter().any(|p| p.virt >= start && p.virt < end) {
            return Err("mapping overlaps");
        }
        let before = self.pages.len();
        for virt in (start..end).step_by(PAGE as usize) {
            let result = self.leaf(virt).and_then(|entry| {
                let frame = frames::alloc_user_zeroed().ok_or("out of user frames")?;
                let phys = frame.start_address().as_u64();
                // SAFETY: owned entry, non-overlapping page, W^X enforced above.
                unsafe { entry.write(phys | PRESENT | USER | if writable { WRITE } else { 0 } | if executable { 0 } else { NX }) };
                self.pages.push(Mapping { virt, phys, writable, executable, accessible: true });
                USER_FRAMES.fetch_add(1, Ordering::Relaxed);
                Ok(())
            });
            if let Err(e) = result {
                while self.pages.len() > before {
                    let p = self.pages.pop().unwrap();
                    USER_FRAMES.fetch_sub(1, Ordering::Relaxed);
                    let entry = self.leaf(p.virt).expect("existing leaf");
                    // SAFETY: page never exposed to user; no surviving pointer.
                    unsafe {
                        entry.write(0);
                        frames::free(PhysFrame::containing_address(PhysAddr::new(p.phys)))
                    };
                }
                return Err(e);
            }
        }
        // Appends above can fill a previously freed lower address. Sorting
        // only after success leaves rollback's tail-pop ownership unchanged.
        self.pages.sort_unstable_by_key(|mapping| mapping.virt);
        Ok(())
    }

    /// Maps all of `run` at `start` (page aligned, inside the user range) as
    /// user read/write memory that is never executable, and takes a reference
    /// to it. The frames stay owned by the run, not by this space.
    pub fn map_shared(&mut self, start: u64, run: RunId, count: usize) -> Result<(), SharedMapError> {
        let bytes = (count as u64).checked_mul(PAGE).ok_or(SharedMapError::Invalid)?;
        let end = start.checked_add(bytes).ok_or(SharedMapError::Invalid)?;
        if count == 0 || start < PAGE || !start.is_multiple_of(PAGE) || end > USER_END {
            return Err(SharedMapError::Invalid);
        }
        let overlaps_shared = self.shared.iter().any(|m| start < m.start + m.pages as u64 * PAGE && m.start < end);
        if overlaps_shared || self.pages.iter().any(|p| p.virt >= start && p.virt < end) {
            return Err(SharedMapError::Overlap);
        }
        self.shared.try_reserve(1).map_err(|_| SharedMapError::OutOfMemory)?;
        let (base, run_pages) = shared::extent(run).ok_or(SharedMapError::Invalid)?;
        if run_pages != count || !shared::retain(run) {
            return Err(SharedMapError::Invalid);
        }
        for index in 0..count {
            let virt = start + index as u64 * PAGE;
            match self.leaf(virt) {
                // SAFETY: an entry of this space's own tables for a page no
                // other mapping uses; the frame belongs to the run, which this
                // function holds a reference to.
                Ok(entry) => unsafe { entry.write((base + index as u64 * PAGE) | PRESENT | USER | WRITE | NX) },
                Err(_) => {
                    for done in 0..index {
                        if let Ok(entry) = self.leaf(start + done as u64 * PAGE) {
                            // SAFETY: undoing entries written above; never reached user code.
                            unsafe { entry.write(0) };
                        }
                    }
                    shared::release(run);
                    return Err(SharedMapError::OutOfMemory);
                }
            }
        }
        self.shared.push(SharedMapping { start, pages: count, run });
        Ok(())
    }

    /// Clears the page-table entries of a shared mapping (and the TLB if this
    /// space is the active one).
    fn clear_shared(&mut self, start: u64, pages: usize) {
        let active = Cr3::read().0.start_address().as_u64() == self.root;
        for index in 0..pages {
            let virt = start + index as u64 * PAGE;
            if let Ok(entry) = self.leaf(virt) {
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

    pub fn validate(&self, addr: u64, len: usize, write: bool) -> bool {
        if len == 0 {
            return addr < USER_END;
        }
        let Some(end) = addr.checked_add(len as u64) else {
            return false;
        };
        if addr < PAGE || end > USER_END {
            return false;
        }
        let mut page = addr & !(PAGE - 1);
        while page < end {
            if !self.mapping(page).is_some_and(|mapping| mapping.accessible && (!write || mapping.writable)) {
                return false;
            }
            page += PAGE;
        }
        true
    }

    /// Whether a single user instruction page is mapped executable. Used to
    /// validate thread entry points; it is intentionally page-granular because
    /// an entry address may point at any instruction in its text page.
    pub fn is_executable(&self, addr: u64) -> bool {
        addr < USER_END && self.mapping(addr & !(PAGE - 1)).is_some_and(|mapping| mapping.executable && mapping.accessible)
    }

    pub fn copy_in(&self, addr: u64, out: &mut [u8]) -> Result<(), &'static str> {
        if !self.validate(addr, out.len(), false) {
            return Err("invalid user buffer");
        }
        self.copy(addr, out.as_mut_ptr(), out.len(), false);
        Ok(())
    }

    pub fn copy_out(&self, addr: u64, data: &[u8]) -> Result<(), &'static str> {
        if !self.validate(addr, data.len(), true) {
            return Err("invalid user buffer");
        }
        self.copy(addr, data.as_ptr().cast_mut(), data.len(), true);
        Ok(())
    }

    // Copies are performed through HHDM aliases, even while another CR3 is active.
    fn copy(&self, mut addr: u64, mut buffer: *mut u8, mut len: usize, to_user: bool) {
        while len > 0 {
            let page = addr & !(PAGE - 1);
            let offset = addr - page;
            let mapping = self.mapping(page).expect("validated page");
            let n = len.min((PAGE - offset) as usize);
            let phys = phys_to_virt(PhysAddr::new(mapping.phys + offset)).as_mut_ptr::<u8>();
            // SAFETY: complete range validated before copying; owned physical
            // pages do not alias the kernel buffer. The single-CPU scheduler
            // lock keeps sibling threads from changing mappings during a copy.
            unsafe {
                if to_user {
                    core::ptr::copy_nonoverlapping(buffer, phys, n);
                } else {
                    core::ptr::copy_nonoverlapping(phys, buffer, n);
                }
                buffer = buffer.add(n);
            }
            addr += n as u64;
            len -= n;
        }
    }

    pub fn load_segment(&self, addr: u64, data: &[u8]) {
        assert!(self.validate(addr, data.len(), false));
        // Loader may fill read-only text before the space can execute.
        self.copy(addr, data.as_ptr().cast_mut(), data.len(), true);
    }

    /// Whether every page of `[start, start + count * PAGE)` is a private mapping of
    /// this space, whatever its protection.
    pub fn is_mapped(&self, start: u64, count: u64) -> bool {
        let Some(end) = count.checked_mul(PAGE).and_then(|len| start.checked_add(len)) else { return false };
        if start < PAGE || end > USER_END || !start.is_multiple_of(PAGE) {
            return false;
        }
        (start..end).step_by(PAGE as usize).all(|page| self.mapping(page).is_some())
    }

    /// Changes the protection of `count` private pages from `start` (`mprotect`).
    /// `readable` is false only for `PROT_NONE`; a page is never writable and
    /// executable at once (W^X), and every page must already be mapped, otherwise
    /// nothing changes.
    pub fn protect(&mut self, start: u64, count: u64, readable: bool, writable: bool, executable: bool) -> Result<(), &'static str> {
        if writable && executable || !readable && (writable || executable) {
            return Err("write and execute together are refused");
        }
        if count == 0 || !self.is_mapped(start, count) {
            return Err("range is not mapped");
        }
        let root = self.root;
        let active = Cr3::read().0.start_address().as_u64() == root;
        for index in 0..count {
            let virt = start + index * PAGE;
            let position = self.pages.binary_search_by_key(&virt, |mapping| mapping.virt).expect("checked above");
            let mapping = &mut self.pages[position];
            mapping.accessible = readable;
            mapping.writable = writable;
            mapping.executable = executable;
            let entry = Self::existing_leaf(root, virt).expect("a mapped page has its page table");
            let value = if readable {
                mapping.phys | PRESENT | USER | if writable { WRITE } else { 0 } | if executable { 0 } else { NX }
            } else {
                0
            };
            // SAFETY: the leaf entry of a page this space owns; the call is a synchronous
            // system call, so user code cannot run while it changes.
            unsafe { entry.write(value) };
            if active {
                x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
            }
        }
        Ok(())
    }

    pub fn unmap(&mut self, start: u64, count: u64) -> Result<(), &'static str> {
        let len = count.checked_mul(PAGE).ok_or("range overflow")?;
        if !start.is_multiple_of(PAGE) || count == 0 || !self.is_mapped(start, count) {
            return Err("invalid free range");
        }
        let root = self.root;
        let active = Cr3::read().0.start_address().as_u64() == root;
        // Compact once rather than repeatedly searching and swap-removing a
        // page. This preserves sorted lookup and allocates no kernel memory.
        self.pages.retain(|p| {
            if p.virt < start || p.virt >= start + len {
                return true;
            }
            let entry = Self::existing_leaf(root, p.virt).expect("validated page table");
            // SAFETY: synchronous syscall, user cannot execute during removal.
            unsafe {
                entry.write(0);
                frames::free(PhysFrame::containing_address(PhysAddr::new(p.phys)))
            };
            USER_FRAMES.fetch_sub(1, Ordering::Relaxed);
            if active {
                x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(p.virt));
            }
            false
        });
        Ok(())
    }
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        assert_ne!(Cr3::read().0.start_address().as_u64(), self.root, "freeing active address space");
        // The tables are freed below, so the entries need no clearing; the
        // runs just lose this space's reference.
        for mapping in self.shared.drain(..) {
            shared::release(mapping.run);
        }
        USER_FRAMES.fetch_sub(self.frame_count() as u64, Ordering::Relaxed);
        for p in &self.pages {
            // SAFETY: space is inactive, owned pages are inaccessible to others.
            unsafe { frames::free(PhysFrame::containing_address(PhysAddr::new(p.phys))) };
        }
        for &table in self.tables.iter().rev() {
            // SAFETY: all user mappings are dead; kernel half not owned/freed.
            unsafe { frames::free(table) };
        }
    }
}
