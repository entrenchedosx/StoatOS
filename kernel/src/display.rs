//! The display: a back buffer in system memory and the framebuffer behind it.
//!
//! All rendering goes into the back buffer; only damaged rectangles are copied
//! to the (slow, write-combined) video memory.

use tiger_gfx::canvas::{Canvas, Surface};
use tiger_gfx::color::Color;
use tiger_gfx::geom::{Rect, Size};
use tiger_gfx::pixel::FormatError;

use crate::boot::FramebufferInfo;
use crate::drivers::framebuffer::Framebuffer;

/// Back buffer plus framebuffer.
pub struct Display {
    framebuffer: Framebuffer,
    back: Surface,
}

impl Display {
    /// Opens the boot framebuffer.
    ///
    /// # Safety
    /// See [`Framebuffer::new`]: `info` must describe the mapped boot
    /// framebuffer, and nothing else may draw to it while the display lives.
    pub unsafe fn new(info: &FramebufferInfo) -> Result<Self, FormatError> {
        // SAFETY: forwarded to the caller.
        let framebuffer = unsafe { Framebuffer::new(info)? };
        let back = Surface::filled(info.width as i32, info.height as i32, Color::BLACK);
        Ok(Self { framebuffer, back })
    }

    pub fn size(&self) -> Size {
        self.back.size()
    }

    pub fn bounds(&self) -> Rect {
        self.back.bounds()
    }

    /// Canvas over the whole back buffer.
    pub fn canvas(&mut self) -> Canvas<'_> {
        self.back.canvas()
    }

    /// Copies damaged rectangles of the back buffer to the screen.
    pub fn present(&mut self, rects: &[Rect]) {
        let stride = self.back.width() as usize;
        for &rect in rects {
            self.framebuffer.present(self.back.pixels(), stride, rect);
        }
    }

    /// Copies the entire back buffer to the screen.
    pub fn present_all(&mut self) {
        let bounds = self.bounds();
        self.present(&[bounds]);
    }
}
