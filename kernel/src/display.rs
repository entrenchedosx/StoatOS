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

/// Rendering statistics since boot.
#[derive(Debug, Clone, Copy, Default)]
pub struct RenderStats {
    pub frames: u64,
    /// Pixels copied to the framebuffer.
    pub pixels_presented: u64,
    pub total_ms: u64,
    pub max_ms: u64,
    pub last_ms: u64,
}

static STATS: crate::sync::SpinLock<RenderStats> =
    crate::sync::SpinLock::new("render-stats", RenderStats { frames: 0, pixels_presented: 0, total_ms: 0, max_ms: 0, last_ms: 0 });

/// Records one composed-and-presented frame.
pub fn record_frame(duration_ms: u64, pixels: u64) {
    let mut s = STATS.lock();
    s.frames += 1;
    s.pixels_presented += pixels;
    s.total_ms += duration_ms;
    s.max_ms = s.max_ms.max(duration_ms);
    s.last_ms = duration_ms;
}

/// A snapshot of the rendering statistics.
pub fn stats() -> RenderStats {
    *STATS.lock()
}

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

    /// Canvas over the whole back buffer.
    pub fn canvas(&mut self) -> Canvas<'_> {
        self.back.canvas()
    }

    /// Pixels of the back buffer, for the test-only same-frame comparator.
    #[cfg(feature = "glass-cache-check")]
    pub fn pixels(&self) -> &[u32] {
        self.back.pixels()
    }

    /// Copies damaged rectangles of the back buffer to the screen.
    pub fn present(&mut self, rects: &[Rect]) {
        let stride = self.back.width() as usize;
        for &rect in rects {
            self.framebuffer.present(self.back.pixels(), stride, rect);
        }
    }
}
