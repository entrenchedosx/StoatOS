//! Virtual memory: the kernel's own page tables.
//!
//! At boot StoatOS replaces Limine's page tables with its own:
//!
//! * the **direct map** (HHDM) of RAM and boot-provided regions uses 2 MiB
//!   pages where alignment allows, mapped read/write and never executable;
//! * the **kernel image** is mapped per section — text is read+execute, rodata
//!   read-only, data/bss read/write non-executable (W^X);
//! * the **framebuffer** is mapped write-combining through the PAT;
//! * kernel stack **guard pages** are left unmapped.
//!
//! All later mapping work (heap growth, device registers) goes through the
//! functions in this module, which serialise on one lock.

use core::sync::atomic::{AtomicU64, Ordering};

use x86_64::registers::control::{Cr3, Cr3Flags};
use x86_64::registers::model_specific::{Efer, EferFlags};
use x86_64::structures::paging::mapper::{MapToError, UnmapError};
use x86_64::structures::paging::{
    Mapper, OffsetPageTable, Page, PageTable, PageTableFlags as Flags, PhysFrame, Size2MiB, Size4KiB, Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use super::frames::{self, TableFrameAllocator};
use super::layout::{self, LARGE_PAGE_SIZE, PAGE_SIZE, align_down, align_up};
use super::phys_to_virt;
use crate::arch;
use crate::boot::{BootInfo, MAX_MEMORY_REGIONS, RegionKind};
use crate::sync::{Once, SpinLock};

static KERNEL_SPACE: Once<SpinLock<OffsetPageTable<'static>>> = Once::new();
static MMIO_NEXT: AtomicU64 = AtomicU64::new(layout::MMIO_BASE);

/// Errors from mapping operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapError {
    /// No physical frames left for the page or its page tables.
    OutOfMemory,
    /// A page in the range is already mapped.
    AlreadyMapped,
    /// The requested virtual range lies outside the allowed window.
    InvalidRange,
}

unsafe extern "C" {
    static __kernel_start: u8;
    static __text_start: u8;
    static __text_end: u8;
    static __rodata_start: u8;
    static __rodata_end: u8;
    static __data_start: u8;
    static __data_end: u8;
}

fn symbol(p: *const u8) -> u64 {
    p as u64
}

/// Execute-disable bit, if the CPU enabled it (otherwise setting it faults).
fn no_execute() -> Flags {
    if Efer::read().contains(EferFlags::NO_EXECUTE_ENABLE) { Flags::NO_EXECUTE } else { Flags::empty() }
}

/// Flags for ordinary kernel data: present, writable, non-executable.
pub fn kernel_data_flags() -> Flags {
    Flags::PRESENT | Flags::WRITABLE | no_execute()
}

/// Intermediate page-table entries are always permissive; the leaf entry
/// decides the effective permissions.
const TABLE_FLAGS: Flags = Flags::PRESENT.union(Flags::WRITABLE);

/// Builds the kernel address space and switches to it.
pub fn init(boot: &BootInfo) {
    let pml4_frame = frames::alloc_zeroed().expect("out of memory building the kernel page tables");
    // SAFETY: the frame is freshly allocated, zeroed, and reachable through the
    // direct map; nothing else aliases it.
    let table: &'static mut PageTable = unsafe { &mut *phys_to_virt(pml4_frame.start_address()).as_mut_ptr::<PageTable>() };
    // SAFETY: `hhdm_offset` is the offset at which all physical memory
    // (including every page-table frame) is mapped in the active tables.
    let mut mapper = unsafe { OffsetPageTable::new(table, VirtAddr::new(boot.hhdm_offset)) };

    let direct = map_direct_map(&mut mapper, boot);
    let image = map_kernel_image(&mut mapper, boot);
    let fb = map_framebuffer(&mut mapper, boot);

    // SAFETY: the new tables map everything the kernel is executing from (the
    // image), its stacks, the heap-to-be (nothing yet), the direct map that all
    // physical-address access goes through, and the framebuffer.
    unsafe { Cr3::write(pml4_frame, Cr3Flags::empty()) };

    crate::log::info!(
        "paging",
        "kernel page tables active: direct map {} MiB, image {} KiB, framebuffer {} KiB (PML4 {:#x})",
        direct / (1024 * 1024),
        image / 1024,
        fb / 1024,
        pml4_frame.start_address()
    );
    assert!(KERNEL_SPACE.set(SpinLock::new("kernel-space", mapper)).is_ok(), "paging initialised twice");
}

/// Maps RAM and bootloader-provided regions into the direct map. Returns bytes mapped.
fn map_direct_map(mapper: &mut OffsetPageTable<'static>, boot: &BootInfo) -> u64 {
    // Coalesce the regions we want in the direct map into page-aligned ranges.
    let mut ranges = [(0u64, 0u64); MAX_MEMORY_REGIONS];
    let mut count = 0;
    for region in boot.memory_map.regions() {
        let wanted = matches!(
            region.kind,
            RegionKind::Usable
                | RegionKind::BootloaderReclaimable
                | RegionKind::ExecutableAndModules
                | RegionKind::AcpiReclaimable
                | RegionKind::AcpiNvs
                | RegionKind::ReservedMapped
        );
        if !wanted || region.length == 0 {
            continue;
        }
        let start = align_down(region.base, PAGE_SIZE);
        let end = align_up(region.end(), PAGE_SIZE);
        if count > 0 && start <= ranges[count - 1].1 {
            ranges[count - 1].1 = ranges[count - 1].1.max(end);
        } else {
            ranges[count] = (start, end);
            count += 1;
        }
    }

    let flags = kernel_data_flags();
    let large_ok = boot.hhdm_offset.is_multiple_of(LARGE_PAGE_SIZE);
    let mut total = 0;
    for &(start, end) in &ranges[..count] {
        let mut addr = start;
        while addr < end {
            let virt = VirtAddr::new(boot.hhdm_offset + addr);
            let phys = PhysAddr::new(addr);
            let step = if large_ok && addr % LARGE_PAGE_SIZE == 0 && addr + LARGE_PAGE_SIZE <= end {
                let page = Page::<Size2MiB>::containing_address(virt);
                let frame = PhysFrame::<Size2MiB>::containing_address(phys);
                // SAFETY: new tables not yet active; mapping RAM RW+NX in the direct map.
                unsafe { mapper.map_to_with_table_flags(page, frame, flags, TABLE_FLAGS, &mut TableFrameAllocator) }
                    .expect("mapping direct-map large page")
                    .ignore();
                LARGE_PAGE_SIZE
            } else {
                let page = Page::<Size4KiB>::containing_address(virt);
                let frame = PhysFrame::<Size4KiB>::containing_address(phys);
                // SAFETY: as above, for a 4 KiB page.
                unsafe { mapper.map_to_with_table_flags(page, frame, flags, TABLE_FLAGS, &mut TableFrameAllocator) }
                    .expect("mapping direct-map page")
                    .ignore();
                PAGE_SIZE
            };
            addr += step;
            total += step;
        }
    }
    total
}

/// Maps the kernel's own sections with W^X permissions. Returns bytes mapped.
fn map_kernel_image(mapper: &mut OffsetPageTable<'static>, boot: &BootInfo) -> u64 {
    assert_eq!(symbol(&raw const __kernel_start), boot.kernel_virtual_base, "kernel linked at a different address than Limine loaded it");
    let nx = no_execute();
    let sections = [
        ("text", symbol(&raw const __text_start), symbol(&raw const __text_end), Flags::PRESENT),
        ("rodata", symbol(&raw const __rodata_start), symbol(&raw const __rodata_end), Flags::PRESENT | nx),
        ("data+bss", symbol(&raw const __data_start), symbol(&raw const __data_end), Flags::PRESENT | Flags::WRITABLE | nx),
    ];
    let mut total = 0;
    for (name, start, end, flags) in sections {
        assert!(start % PAGE_SIZE == 0 && end % PAGE_SIZE == 0 && start < end, "section {name} not page aligned");
        let mut virt = start;
        while virt < end {
            if arch::stack::is_guard_page(virt) {
                virt += PAGE_SIZE;
                continue; // leave unmapped: a stack overflow must fault
            }
            let phys = virt - boot.kernel_virtual_base + boot.kernel_physical_base;
            let page = Page::<Size4KiB>::containing_address(VirtAddr::new(virt));
            let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(phys));
            // SAFETY: maps the kernel's own, already-loaded sections with
            // permissions no broader than what the section needs.
            unsafe { mapper.map_to_with_table_flags(page, frame, flags, TABLE_FLAGS, &mut TableFrameAllocator) }
                .expect("mapping kernel image page")
                .ignore();
            total += PAGE_SIZE;
            virt += PAGE_SIZE;
        }
    }
    total
}

/// Maps the framebuffer write-combining. Returns bytes mapped.
fn map_framebuffer(mapper: &mut OffsetPageTable<'static>, boot: &BootInfo) -> u64 {
    let Some(fb) = boot.framebuffer else {
        return 0;
    };
    let hhdm = boot.hhdm_offset;
    assert!(fb.address >= hhdm, "framebuffer address {:#x} is not in the direct map", fb.address);
    let start_phys = align_down(fb.address - hhdm, PAGE_SIZE);
    let end_phys = align_up(fb.address - hhdm + fb.byte_len() as u64, PAGE_SIZE);

    // Write-combining needs PAT entry 5: PAT bit set, PCD clear, PWT set. The
    // `x86_64` mapper refuses the PAT bit (bit 7, which it calls HUGE_PAGE) on
    // 4 KiB pages, so map write-through and set the PAT bit in the PTE directly.
    // Without PAT support plain write-through is the best available type.
    let use_pat = arch::cpu::info().features.pat;
    let flags = kernel_data_flags() | Flags::WRITE_THROUGH;
    let mut phys = start_phys;
    while phys < end_phys {
        let virt = VirtAddr::new(hhdm + phys);
        let page = Page::<Size4KiB>::containing_address(virt);
        let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(phys));
        // SAFETY: the framebuffer is device memory owned by the display driver;
        // the mapping is RW+NX with a cache type suited to video memory.
        unsafe { mapper.map_to_with_table_flags(page, frame, flags, TABLE_FLAGS, &mut TableFrameAllocator) }
            .expect("mapping framebuffer page")
            .ignore();
        if use_pat {
            let pml4 = mapper.level_4_table() as *const PageTable as u64 - hhdm;
            let (entry, level) = leaf_entry(pml4, virt.as_u64()).expect("framebuffer PTE just mapped");
            assert_eq!(level, 0, "framebuffer mapped with a large page");
            // SAFETY: `entry` points at the PTE we just created inside a page
            // table we own, and the new tables are not yet active.
            unsafe { entry.write_volatile(entry.read_volatile() | PTE_PAT_4K) };
        }
        phys += PAGE_SIZE;
    }
    end_phys - start_phys
}

fn space() -> &'static SpinLock<OffsetPageTable<'static>> {
    KERNEL_SPACE.expect("kernel address space")
}

/// Maps `pages` fresh, zeroed frames at `start` with `flags`.
///
/// On failure every page mapped by this call is unmapped and freed again.
pub fn map_new_pages(start: VirtAddr, pages: u64, flags: Flags) -> Result<(), MapError> {
    let mut space = space().lock();
    for i in 0..pages {
        let page = Page::<Size4KiB>::containing_address(start + i * PAGE_SIZE);
        let result = frames::alloc_zeroed().ok_or(MapError::OutOfMemory).and_then(|frame| {
            // SAFETY: maps a frame we exclusively own at a caller-chosen kernel
            // address; the caller guarantees the range is not otherwise in use.
            match unsafe { space.map_to_with_table_flags(page, frame, flags, TABLE_FLAGS, &mut TableFrameAllocator) } {
                Ok(flush) => {
                    flush.flush();
                    Ok(())
                }
                Err(e) => {
                    // SAFETY: the frame was never mapped, so no one else can use it.
                    unsafe { frames::free(frame) };
                    Err(match e {
                        MapToError::FrameAllocationFailed => MapError::OutOfMemory,
                        _ => MapError::AlreadyMapped,
                    })
                }
            }
        });
        if let Err(e) = result {
            for j in 0..i {
                let page = Page::<Size4KiB>::containing_address(start + j * PAGE_SIZE);
                if let Ok((frame, flush)) = space.unmap(page) {
                    flush.flush();
                    // SAFETY: the frame was allocated above and is now unmapped.
                    unsafe { frames::free(frame) };
                }
            }
            return Err(e);
        }
    }
    Ok(())
}

/// Unmaps `pages` pages at `start`, returning their frames to the allocator.
pub fn unmap_pages(start: VirtAddr, pages: u64) -> Result<(), UnmapError> {
    let mut space = space().lock();
    for i in 0..pages {
        let page = Page::<Size4KiB>::containing_address(start + i * PAGE_SIZE);
        let (frame, flush) = space.unmap(page)?;
        flush.flush();
        // SAFETY: the page is unmapped; the frame was allocated by `map_new_pages`.
        unsafe { frames::free(frame) };
    }
    Ok(())
}

/// Maps device registers (uncached, non-executable) and returns the virtual
/// address corresponding to `phys`.
pub fn map_mmio(phys: u64, len: u64) -> Result<VirtAddr, MapError> {
    let offset = phys % PAGE_SIZE;
    let pages = align_up(offset + len, PAGE_SIZE) / PAGE_SIZE;
    let size = pages * PAGE_SIZE;
    let base = MMIO_NEXT.fetch_add(size, Ordering::Relaxed);
    if base + size > layout::MMIO_BASE + layout::MMIO_SIZE {
        return Err(MapError::InvalidRange);
    }
    let flags = Flags::PRESENT | Flags::WRITABLE | Flags::NO_CACHE | Flags::WRITE_THROUGH | no_execute();
    let mut space = space().lock();
    for i in 0..pages {
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(base + i * PAGE_SIZE));
        let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(align_down(phys, PAGE_SIZE) + i * PAGE_SIZE));
        // SAFETY: maps device memory uncached at a fresh address in the MMIO window.
        unsafe { space.map_to_with_table_flags(page, frame, flags, TABLE_FLAGS, &mut TableFrameAllocator) }
            .map_err(|_| MapError::OutOfMemory)?
            .flush();
    }
    Ok(VirtAddr::new(base + offset))
}

/// Translates a kernel virtual address to its physical address.
pub fn translate(virt: VirtAddr) -> Option<PhysAddr> {
    space().lock().translate_addr(virt)
}

/// Leaf page-table flags of the mapping containing `virt`, if mapped.
pub fn flags_of(virt: VirtAddr) -> Option<Flags> {
    use x86_64::structures::paging::mapper::TranslateResult;
    match space().lock().translate(virt) {
        TranslateResult::Mapped { flags, .. } => Some(flags),
        _ => None,
    }
}

/// Whether every page touched by `[virt, virt + len)` is mapped. Used before
/// reading firmware-described physical ranges through the direct map.
pub fn is_mapped_range(virt: VirtAddr, len: usize) -> bool {
    if len == 0 {
        return false;
    }
    let Some(last) = len.checked_sub(1) else { return false };
    let Some(end) = virt.as_u64().checked_add(last as u64) else { return false };
    let mut page = align_down(virt.as_u64(), PAGE_SIZE);
    loop {
        if flags_of(VirtAddr::new(page)).is_none() {
            return false;
        }
        if page >= align_down(end, PAGE_SIZE) {
            return true;
        }
        match page.checked_add(PAGE_SIZE) {
            Some(next) => page = next,
            None => return false,
        }
    }
}

const PTE_PRESENT: u64 = 1;
const PTE_PAGE_SIZE: u64 = 1 << 7;
/// PAT selector bit in a 4 KiB page-table entry.
const PTE_PAT_4K: u64 = 1 << 7;
const PTE_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// Whether `addr` is a canonical 48-bit virtual address.
fn is_canonical(addr: u64) -> bool {
    let top = (addr as i64) >> 47;
    top == 0 || top == -1
}

/// Walks the page tables rooted at physical address `pml4` to the leaf entry
/// that maps `virt`. Returns a pointer to that entry and its level (0 = 4 KiB,
/// 1 = 2 MiB, 2 = 1 GiB), or `None` if the address is not mapped.
///
/// Reads page-table memory through the direct map without taking any lock.
fn leaf_entry(pml4: u64, virt: u64) -> Option<(*mut u64, u32)> {
    if !is_canonical(virt) {
        return None;
    }
    let hhdm = super::hhdm_offset();
    let mut table = pml4;
    for level in (0..4u32).rev() {
        let index = ((virt >> (12 + 9 * level)) & 0x1FF) as usize;
        let entry = (hhdm + table) as *mut u64;
        // SAFETY: `table` is a page-table frame, which the direct map covers, and
        // `index` < 512 keeps the access inside that frame.
        let entry = unsafe { entry.add(index) };
        // SAFETY: as above; a single aligned u64 read.
        let value = unsafe { entry.read_volatile() };
        if value & PTE_PRESENT == 0 {
            return None;
        }
        if level == 0 || (level <= 2 && value & PTE_PAGE_SIZE != 0) {
            return Some((entry, level));
        }
        table = value & PTE_ADDR_MASK;
    }
    None
}

/// Lock-free check whether `addr` is mapped in the *active* address space.
///
/// Walks the live page tables read-only. Used by the fatal-error backtrace
/// walker, which must not take locks and must never fault.
pub fn is_mapped_in_active_space(addr: u64) -> bool {
    leaf_entry(Cr3::read().0.start_address().as_u64(), addr).is_some()
}
