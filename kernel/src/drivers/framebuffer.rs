//! Linear framebuffer driver.
//!
//! Limine hands the kernel a framebuffer described by width, height, pitch and
//! per-channel bit positions. `tiger-gfx` validates that description and
//! converts canonical `0x00RRGGBB` pixels into the hardware layout; this module
//! owns the mapped memory and performs the copies. The common case — 32 bits
//! per pixel, red at bit 16 — is a row-wise `memcpy`.

use tiger_gfx::geom::Rect;
use tiger_gfx::pixel::{Channel, FormatError, PixelFormat};

use crate::boot::{ChannelLayout, FramebufferInfo};

/// The mapped boot framebuffer.
pub struct Framebuffer {
    base: *mut u8,
    width: usize,
    height: usize,
    pitch: usize,
    format: PixelFormat,
}

// SAFETY: the framebuffer is device memory owned exclusively by whoever holds
// the `Framebuffer`; the raw pointer is never shared.
unsafe impl Send for Framebuffer {}

/// Converts the bootloader's channel description.
pub fn pixel_format(info: &FramebufferInfo) -> Result<PixelFormat, FormatError> {
    let channel = |c: ChannelLayout| Channel { size: c.size, shift: c.shift };
    PixelFormat::new(
        info.width,
        info.height,
        info.pitch,
        info.bits_per_pixel,
        channel(info.red),
        channel(info.green),
        channel(info.blue),
    )
}

impl Framebuffer {
    /// Wraps the boot framebuffer.
    ///
    /// # Safety
    /// `info.address` must be the virtual address of mapped, writable video
    /// memory of at least `info.pitch * info.height` bytes (the kernel maps it
    /// during paging initialisation), and no other code may write to it while
    /// the returned value is in use.
    pub unsafe fn new(info: &FramebufferInfo) -> Result<Self, FormatError> {
        let format = pixel_format(info)?;
        Ok(Self { base: info.address as *mut u8, width: info.width, height: info.height, pitch: info.pitch, format })
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn format(&self) -> PixelFormat {
        self.format
    }

    /// Copies the `rect` region of a canonical-format pixel buffer to the
    /// screen. `src` holds the whole screen with `src_stride` pixels per row.
    pub fn present(&mut self, src: &[u32], src_stride: usize, rect: Rect) {
        let screen = Rect::new(0, 0, self.width as i32, self.height as i32);
        let r = rect.intersection(&screen);
        if r.is_empty() || src_stride < self.width || src.len() < src_stride * r.bottom() as usize {
            return;
        }
        let bpp = self.format.bytes_per_pixel();
        let (x0, w) = (r.x as usize, r.w as usize);
        for y in r.y as usize..r.bottom() as usize {
            let src_row = &src[y * src_stride + x0..y * src_stride + x0 + w];
            // SAFETY: the row lies inside the framebuffer: the rect is clipped to
            // the screen, and the pitch was validated to hold a full row. The
            // framebuffer is exclusively ours (see `new`).
            let dst = unsafe { core::slice::from_raw_parts_mut(self.base.add(y * self.pitch + x0 * bpp), w * bpp) };
            self.format.write_row(dst, src_row);
        }
        // Write-combining buffers drain lazily; order and flush them so the
        // update becomes visible promptly.
        // SAFETY: `sfence` only orders stores.
        unsafe { core::arch::asm!("sfence", options(nostack, preserves_flags)) };
    }
}
