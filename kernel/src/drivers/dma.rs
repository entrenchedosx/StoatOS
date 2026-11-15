//! Small, explicit DMA ownership for legacy PCI devices.
//!
//! There is no IOMMU abstraction here. A [`DmaBuffer`] allocates physically
//! contiguous, page-aligned frames, records the device address limit that was
//! checked at allocation time, and frees the frames on drop. Callers that must
//! keep the memory alive after a failed device reset call [`DmaBuffer::leak`].
//!
//! This is deliberately not a general-purpose DMA allocator: it supports the
//! 32-bit legacy virtio transport and documents that no DMA isolation exists
//! without an IOMMU.

use x86_64::PhysAddr;
use x86_64::structures::paging::{PhysFrame, Size4KiB};

use crate::memory::{frames, phys_to_virt};

/// The largest physical address a legacy PCI function can name.
const LEGACY_DMA_LIMIT: u64 = 1 << 32;

pub struct DmaBuffer {
    frame: PhysFrame<Size4KiB>,
    pages: usize,
    active: bool,
}

impl DmaBuffer {
    /// Allocates `pages` contiguous 4 KiB frames, aligned to `align_pages`.
    /// Fails unless the entire range is below the legacy 32-bit DMA limit.
    pub fn allocate_legacy(pages: usize, align_pages: usize) -> Option<Self> {
        if pages == 0 || align_pages == 0 || !align_pages.is_power_of_two() {
            return None;
        }
        let frame = frames::alloc_contiguous(pages, align_pages)?;
        let start = frame.start_address().as_u64();
        let end = start.checked_add((pages as u64).checked_mul(4096)?)?;
        if end > LEGACY_DMA_LIMIT {
            // SAFETY: every frame in the contiguous run is still exclusively ours.
            for page in 0..pages {
                // SAFETY: this run of frames was just allocated and is not published to a device.
                unsafe { frames::free(PhysFrame::containing_address(PhysAddr::new(start + page as u64 * 4096))) };
            }
            return None;
        }
        Some(Self { frame, pages, active: true })
    }

    pub fn physical(&self) -> PhysAddr {
        self.frame.start_address()
    }

    pub fn virtual_address(&self) -> u64 {
        phys_to_virt(self.physical()).as_u64()
    }

    pub fn pages(&self) -> usize {
        self.pages
    }

    /// Maps an offset in this allocation to a kernel virtual pointer.
    pub fn ptr(&self, offset: usize) -> *mut u8 {
        assert!(offset < self.pages * 4096, "DMA offset outside allocation");
        (self.virtual_address() + offset as u64) as *mut u8
    }

    /// Keeps the frames allocated forever. Used only when a device reset could
    /// not be acknowledged and freeing the arena would permit DMA into reused
    /// memory.
    pub fn leak(&mut self) {
        self.active = false;
    }
}

impl Drop for DmaBuffer {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let start = self.physical().as_u64();
        for page in 0..self.pages {
            // SAFETY: the buffer owns every frame and the device no longer uses
            // it; callers leak the buffer instead when that is not established.
            unsafe { frames::free(PhysFrame::containing_address(PhysAddr::new(start + page as u64 * 4096))) };
        }
        self.active = false;
    }
}
