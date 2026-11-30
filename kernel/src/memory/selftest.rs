//! Boot-time self-tests for the memory subsystem.
//!
//! These run on every boot and panic on the first failure: a kernel whose frame
//! allocator, mapper or heap is broken must not go on to run a desktop on top.
//! Results are logged to the serial console so automated smoke tests can check
//! them.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use x86_64::VirtAddr;
use x86_64::structures::paging::PageTableFlags as Flags;

use super::layout::{PAGE_SIZE, SCRATCH_BASE};
use super::{frames, heap, paging};
use crate::arch;

/// Runs every memory self-test.
pub fn run() {
    frame_allocator();
    page_mapper();
    cow_teardown();
    file_mapping_quota();
    user_layout();
    kernel_protections();
    kernel_heap();
    crate::log::info!("selftest", "memory: all self-tests passed");
}

fn frame_allocator() {
    let before = frames::stats();

    // Many single frames: unique, page aligned, inside the managed range.
    const N: usize = 2048;
    let mut taken = Vec::with_capacity(N);
    for _ in 0..N {
        taken.push(frames::alloc().expect("frame self-test: out of frames").start_address().as_u64());
    }
    let mut sorted = taken.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), N, "frame allocator returned a duplicate frame");
    assert!(taken.iter().all(|a| a % PAGE_SIZE == 0 && *a >= 0x10_0000), "frame outside allowed range");
    assert_eq!(frames::stats().free_frames, before.free_frames - N as u64);
    for a in &taken {
        // SAFETY: each frame was allocated above and is unused.
        unsafe { frames::free(x86_64::structures::paging::PhysFrame::containing_address(x86_64::PhysAddr::new(*a))) };
    }
    assert_eq!(frames::stats().free_frames, before.free_frames, "frames leaked");

    // Contiguous, aligned allocation.
    let run = frames::alloc_contiguous(512, 512).expect("frame self-test: no 2 MiB run");
    assert_eq!(run.start_address().as_u64() % (512 * PAGE_SIZE), 0);
    for i in 0..512u64 {
        // SAFETY: frames belong to the run allocated above.
        unsafe { frames::free(x86_64::structures::paging::PhysFrame::containing_address(run.start_address() + i * PAGE_SIZE)) };
    }

    // Zeroed allocations really are zero, even right after dirtying a frame.
    let dirty = frames::alloc().expect("frame");
    let ptr = super::phys_to_virt(dirty.start_address()).as_mut_ptr::<u8>();
    // SAFETY: the frame is owned and mapped through the direct map.
    unsafe { core::ptr::write_bytes(ptr, 0xA5, PAGE_SIZE as usize) };
    // SAFETY: frame is owned; no references remain.
    unsafe { frames::free(dirty) };
    let clean = frames::alloc_zeroed().expect("frame");
    let ptr = super::phys_to_virt(clean.start_address()).as_ptr::<u8>();
    // SAFETY: the frame is owned and mapped.
    let all_zero = (0..PAGE_SIZE as usize).all(|i| unsafe { *ptr.add(i) } == 0);
    assert!(all_zero, "alloc_zeroed returned a dirty frame");
    // SAFETY: frame is owned; no references remain.
    unsafe { frames::free(clean) };
    crate::log::info!("selftest", "frames: ok ({} allocations, contiguous 2 MiB, zeroing)", N);
}

/// A COW frame is shared by an address space and every fork that inherited
/// it. Only when both sides are gone may the frame be returned to the frame
/// allocator. This catches a reference count that reaches zero while the
/// physical frame is leaked.
fn cow_teardown() {
    let before = frames::stats().free_frames;
    let kernel_root = x86_64::registers::control::Cr3::read().0.start_address().as_u64();
    let mut parent = super::user::AddressSpace::new(kernel_root).expect("COW test: parent address space");
    parent.map(0x4000_0000, 1, true, false).expect("COW test: parent data page");
    let child = parent.fork_copy().expect("COW test: fork");
    drop(child);
    drop(parent);
    let after = frames::stats().free_frames;
    assert_eq!(after, before, "COW teardown leaked {} frame(s)", before.saturating_sub(after));
    crate::log::info!("selftest", "cow: ok (last fork reference returns its frames)");
}

/// File-backed private mappings must honor the per-process frame quota. The
/// second page exceeding the quota also exercises rollback of the first page
/// and of the VMA reserved for the whole mapping.
fn file_mapping_quota() {
    let kernel_root = x86_64::registers::control::Cr3::read().0.start_address().as_u64();
    let mut space = super::user::AddressSpace::new(kernel_root).expect("quota test: address space");
    let committed = space.committed_frames();
    space.set_frame_quota(committed + 1);
    let bytes = [0u8; super::user::PAGE as usize * 2];
    let result = space.map_file_contents(2, super::user::Prot::RW, &bytes);
    assert!(result.is_err(), "file mapping bypassed the frame quota");
    assert_eq!(space.committed_frames(), committed, "failed file mapping leaked frames");
    drop(space);
    crate::log::info!("selftest", "cow: ok (file mapping quota and rollback)");
}

fn page_mapper() {
    let base = VirtAddr::new(SCRATCH_BASE);
    let pages = 4;

    // Intermediate page tables are created on demand and deliberately kept
    // after unmapping. Warm them up first so the leak check below only sees
    // the data frames.
    paging::map_new_pages(base, 1, paging::kernel_data_flags()).expect("warm-up map");
    paging::unmap_pages(base, 1).expect("warm-up unmap");
    let free_before = frames::stats().free_frames;
    paging::map_new_pages(base, pages, paging::kernel_data_flags()).expect("mapping scratch pages");

    // Write a distinct pattern into each page through the new mapping, read it
    // back through the direct map of the backing frame.
    for i in 0..pages {
        let virt = base + i * PAGE_SIZE;
        let phys = paging::translate(virt).expect("scratch page not translatable");
        // SAFETY: both pointers refer to the same just-mapped, exclusively owned frame.
        unsafe {
            *virt.as_mut_ptr::<u64>() = 0xDEAD_BEEF_0000_0000 | i;
            assert_eq!(*super::phys_to_virt(phys).as_ptr::<u64>(), 0xDEAD_BEEF_0000_0000 | i);
        }
    }
    assert!(paging::is_mapped_in_active_space(base.as_u64()));

    paging::unmap_pages(base, pages).expect("unmapping scratch pages");
    assert!(paging::translate(base).is_none(), "page still mapped after unmap");
    assert!(!paging::is_mapped_in_active_space(base.as_u64()));
    assert_eq!(frames::stats().free_frames, free_before, "mapper leaked frames");

    // Double mapping must be refused, not silently remapped.
    paging::map_new_pages(base, 1, paging::kernel_data_flags()).expect("first map");
    assert_eq!(paging::map_new_pages(base, 1, paging::kernel_data_flags()), Err(paging::MapError::AlreadyMapped));
    paging::unmap_pages(base, 1).expect("cleanup");
    crate::log::info!("selftest", "paging: ok (map, translate, unmap, double-map rejected)");
}

fn kernel_protections() {
    unsafe extern "C" {
        static __text_start: u8;
        static __rodata_start: u8;
        static __data_start: u8;
    }
    let text = VirtAddr::new(&raw const __text_start as u64);
    let rodata = VirtAddr::new(&raw const __rodata_start as u64);
    let data = VirtAddr::new(&raw const __data_start as u64);

    let tf = paging::flags_of(text).expect("text unmapped");
    assert!(!tf.contains(Flags::WRITABLE) && !tf.contains(Flags::NO_EXECUTE), "text must be R+X, got {tf:?}");
    let rf = paging::flags_of(rodata).expect("rodata unmapped");
    assert!(!rf.contains(Flags::WRITABLE), "rodata must be read-only, got {rf:?}");
    let df = paging::flags_of(data).expect("data unmapped");
    assert!(df.contains(Flags::WRITABLE), "data must be writable, got {df:?}");
    if x86_64::registers::model_specific::Efer::read().contains(x86_64::registers::model_specific::EferFlags::NO_EXECUTE_ENABLE) {
        assert!(rf.contains(Flags::NO_EXECUTE) && df.contains(Flags::NO_EXECUTE), "data/rodata must be NX");
    }

    // The boot stack's guard page is unmapped; the stack itself is mapped.
    let stack = arch::entry::boot_stack();
    assert!(!paging::is_mapped_in_active_space(stack.guard_base()), "boot stack guard page is mapped");
    assert!(paging::is_mapped_in_active_space(stack.top() - 8), "boot stack unmapped");
    assert!(paging::is_mapped_in_active_space(stack.bottom()), "boot stack bottom unmapped");
    let cr4 = arch::cpu::cr4();
    let features = arch::cpu::info().features;
    if features.smep {
        assert!(cr4 & (1 << 20) != 0, "SMEP is supported but CR4.SMEP is clear");
    }
    if features.smap {
        assert!(cr4 & (1 << 21) != 0, "SMAP is supported but CR4.SMAP is clear");
    }
    crate::log::info!(
        "selftest",
        "protections: ok (W^X sections, NX, stack guards, SMEP={} SMAP={} CR4={:#x})",
        if features.smep { "on" } else { "unsupported" },
        if features.smap { "on" } else { "unsupported" },
        cr4
    );
    crate::sysinfo::record_selftest(
        "protections",
        &alloc::format!(
            "W^X NX stack-guards SMEP={} SMAP={}",
            if features.smep { "on" } else { "unsupported" },
            if features.smap { "on" } else { "unsupported" }
        ),
    );
}

fn user_layout() {
    use super::user::{MMAP_BASE, MMAP_LIMIT, STACK_TOP, THREAD_STACK_TOP, TLS_PAGES, TLS_WINDOW, UserLayout};

    let mut stack_tops = Vec::with_capacity(128);
    for _ in 0..128 {
        let layout = UserLayout::random();
        let stack = layout.stack_top();
        assert!(stack < STACK_TOP && stack.is_multiple_of(PAGE_SIZE), "stack slide is out of range or unaligned");
        assert!(stack >= STACK_TOP - 0x0800_0000, "stack slide exceeds its range");
        assert!((STACK_TOP - stack).is_multiple_of(0x10_0000), "stack slide is not 1 MiB aligned");
        assert!(layout.stack_slide() != 0, "stack slide must never be zero");
        let arena = layout.arena_base();
        assert!(arena > MMAP_BASE && arena < MMAP_LIMIT, "mmap arena slide left its window");
        assert!(arena.is_multiple_of(2 * 1024 * 1024), "mmap arena slide is not 2 MiB aligned");
        assert!(layout.tls_slide() != 0 && layout.tls_slide().is_multiple_of(0x1_0000), "TLS slide is zero or misaligned");
        // The highest TLS slot and the lowest thread stack must not meet, and
        // the main stack must stay above the thread-stack window.
        let tls_end = layout.tls_base(63) + TLS_PAGES * PAGE_SIZE;
        let thread_end = layout.thread_stack_end(63);
        assert!(tls_end < thread_end, "TLS window ran into the thread-stack window");
        assert!(thread_end < THREAD_STACK_TOP && thread_end > TLS_WINDOW, "thread-stack slide left its window");
        assert!(stack > layout.thread_stack_end(0) + 16 * PAGE_SIZE, "main stack overlaps the thread-stack window");
        stack_tops.push(stack);
    }
    stack_tops.sort_unstable();
    stack_tops.dedup();
    assert!(stack_tops.len() >= 32, "stack ASLR produced too few distinct layouts: {}", stack_tops.len());
    crate::log::info!("selftest", "user layout: ok (stack/mmap/TLS/thread slides randomized, {} distinct stacks)", stack_tops.len());
    crate::sysinfo::record_selftest("user-layout", "stack, mmap, TLS and thread-stack randomization bounds and separation");
    crate::log::info!("selftest", "user layout: {} distinct stack layouts in 128 draws", stack_tops.len());
}

fn kernel_heap() {
    let before = heap::stats();

    // Mixed-size allocations with content verification.
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    for i in 0..512usize {
        let len = 1 + (i * 37) % 3000;
        blocks.push((0..len).map(|j| (i + j) as u8).collect());
    }
    for (i, b) in blocks.iter().enumerate() {
        assert!(b.iter().enumerate().all(|(j, v)| *v == (i + j) as u8), "heap block {i} corrupted");
    }
    // Free every other block, then reallocate into the holes.
    for i in (0..blocks.len()).step_by(2) {
        blocks[i] = Vec::new();
    }
    let refill: Vec<Box<[u32; 64]>> = (0..256).map(|i| Box::new([i as u32; 64])).collect();
    assert!(refill.iter().enumerate().all(|(i, b)| b.iter().all(|v| *v == i as u32)));
    drop(refill);

    // Collections and strings.
    let mut map = BTreeMap::new();
    for i in 0..2000u32 {
        map.insert(i.wrapping_mul(2_654_435_761), String::from("tiger"));
    }
    assert_eq!(map.len(), 2000);
    drop(map);
    drop(blocks);

    // Force the heap to grow past its initial size.
    let big = alloc::vec![0x5Au8; (super::layout::HEAP_INITIAL_SIZE + 4 * 1024 * 1024) as usize];
    assert!(big[0] == 0x5A && big[big.len() - 1] == 0x5A);
    let grown = heap::stats();
    assert!(grown.size > before.size, "heap did not grow on demand");
    drop(big);

    let after = heap::stats();
    assert_eq!(after.used, before.used, "heap leaked {} bytes", after.used as i64 - before.used as i64);
    assert_eq!(after.failures, before.failures, "heap reported failures");
    crate::log::info!(
        "selftest",
        "heap: ok (peak {} KiB, grew {} -> {} KiB, no leaks)",
        after.peak / 1024,
        before.size / 1024,
        grown.size / 1024
    );
}
