//! Virtual address space layout (higher half) and page-size constants.
//!
//! ```text
//! 0xffff_8000_0000_0000 ..   HHDM            direct map of physical memory (set by Limine)
//! 0xffff_a000_0000_0000 ..   KERNEL_HEAP     growable heap, up to HEAP_MAX_SIZE
//! 0xffff_c000_0000_0000 ..   MMIO            device registers (uncached), bump allocated
//! 0xffff_d000_0000_0000 ..   SCRATCH         self-test mappings
//! 0xffff_ffff_8000_0000 ..   kernel image    text / rodata / data / bss (see linker.ld)
//! ```

/// Size of a standard page / physical frame.
pub const PAGE_SIZE: u64 = 4096;
/// Size of a 2 MiB large page.
pub const LARGE_PAGE_SIZE: u64 = 2 * 1024 * 1024;

/// Start of the kernel heap window.
pub const HEAP_BASE: u64 = 0xffff_a000_0000_0000;
/// Largest the heap may ever grow to (virtual reservation, not physical).
pub const HEAP_MAX_SIZE: u64 = 1024 * 1024 * 1024;
/// Memory handed to the heap at boot.
pub const HEAP_INITIAL_SIZE: u64 = 16 * 1024 * 1024;
/// Minimum growth step when the heap runs out.
pub const HEAP_GROWTH_STEP: u64 = 8 * 1024 * 1024;

/// Start of the MMIO mapping window.
pub const MMIO_BASE: u64 = 0xffff_c000_0000_0000;
/// Size of the MMIO window.
pub const MMIO_SIZE: u64 = 1024 * 1024 * 1024;

/// Scratch window used only by self-tests that exercise the mapper.
pub const SCRATCH_BASE: u64 = 0xffff_d000_0000_0000;

/// Rounds `value` up to a multiple of `align` (a power of two).
pub const fn align_up(value: u64, align: u64) -> u64 {
    (value + align - 1) & !(align - 1)
}

/// Rounds `value` down to a multiple of `align` (a power of two).
pub const fn align_down(value: u64, align: u64) -> u64 {
    value & !(align - 1)
}

/// Verifies the fixed kernel windows cannot collide with the bootloader's
/// direct map, whose base we do not control.
pub fn check_against_hhdm(hhdm: u64) {
    const MAX_PHYS_COVERED: u64 = 1 << 44; // 16 TiB of RAM is far beyond anything we target
    let hhdm_end = hhdm.saturating_add(MAX_PHYS_COVERED);
    let overlaps = |base: u64, size: u64| base < hhdm_end && base + size > hhdm;
    assert!(
        !overlaps(HEAP_BASE, HEAP_MAX_SIZE) && !overlaps(MMIO_BASE, MMIO_SIZE),
        "HHDM at {hhdm:#x} overlaps the kernel's fixed virtual windows"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_helpers() {
        assert_eq!(align_up(1, 4096), 4096);
        assert_eq!(align_up(4096, 4096), 4096);
        assert_eq!(align_down(8191, 4096), 4096);
    }
}
