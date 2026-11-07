//! Owned lower-half mappings. Kernel-half tables are shared, supervisor-only.
//! No user buffer is ever dereferenced directly: copies use owned physical pages.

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
}

/// Frames owned by every Ring 3 address space (data pages and page tables).
static USER_FRAMES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Total frames held by user address spaces right now.
pub fn user_frames() -> u64 {
    USER_FRAMES.load(core::sync::atomic::Ordering::Relaxed)
}

pub struct AddressSpace {
    root: u64,
    tables: Vec<PhysFrame>,
    pages: Vec<Mapping>,
}

impl AddressSpace {
    pub fn new(kernel_root: u64) -> Result<Self, &'static str> {
        let root = frames::alloc_zeroed().ok_or("out of frames")?;
        // SAFETY: new exclusively owned table, shared kernel-half entries stay
        // supervisor-only and live for the entire kernel lifetime.
        unsafe {
            let dst = phys_to_virt(root.start_address()).as_mut_ptr::<u64>().add(256);
            let src = phys_to_virt(PhysAddr::new(kernel_root)).as_ptr::<u64>().add(256);
            core::ptr::copy_nonoverlapping(src, dst, 256);
        }
        Ok(Self { root: root.start_address().as_u64(), tables: alloc::vec![root], pages: Vec::new() })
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
                let frame = frames::alloc_zeroed().ok_or("out of page-table frames")?;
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
                let frame = frames::alloc_zeroed().ok_or("out of user frames")?;
                let phys = frame.start_address().as_u64();
                // SAFETY: owned entry, non-overlapping page, W^X enforced above.
                unsafe { entry.write(phys | PRESENT | USER | if writable { WRITE } else { 0 } | if executable { 0 } else { NX }) };
                self.pages.push(Mapping { virt, phys, writable });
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
        Ok(())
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
            if !self.pages.iter().any(|p| p.virt == page && (!write || p.writable)) {
                return false;
            }
            page += PAGE;
        }
        true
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
            let mapping = self.pages.iter().find(|p| p.virt == page).expect("validated page");
            let n = len.min((PAGE - offset) as usize);
            let phys = phys_to_virt(PhysAddr::new(mapping.phys + offset)).as_mut_ptr::<u8>();
            // SAFETY: complete range validated before copying; owned physical
            // pages do not alias the kernel buffer. No concurrent user threads.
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

    pub fn unmap(&mut self, start: u64, count: u64) -> Result<(), &'static str> {
        let len = count.checked_mul(PAGE).ok_or("range overflow")?;
        if !start.is_multiple_of(PAGE) || count == 0 || !self.validate(start, len as usize, true) {
            return Err("invalid free range");
        }
        for virt in (start..start + len).step_by(PAGE as usize) {
            let i = self.pages.iter().position(|p| p.virt == virt).unwrap();
            let p = self.pages.swap_remove(i);
            USER_FRAMES.fetch_sub(1, Ordering::Relaxed);
            let entry = self.leaf(virt)?;
            // SAFETY: synchronous syscall, user cannot execute during removal.
            unsafe {
                entry.write(0);
                frames::free(PhysFrame::containing_address(PhysAddr::new(p.phys)))
            };
            if Cr3::read().0.start_address().as_u64() == self.root {
                x86_64::instructions::tlb::flush(x86_64::VirtAddr::new(virt));
            }
        }
        Ok(())
    }
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        assert_ne!(Cr3::read().0.start_address().as_u64(), self.root, "freeing active address space");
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
