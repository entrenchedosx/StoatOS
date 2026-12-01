use stoat_gfx::geom::{Rect, Size};
use stoat_protocol::{CreateSpec, SurfaceInfo, SurfacePresent};
use stoat_rt::{self as rt, Error, Result};
use stoat_ui::UiEvent;

/// Exclusive drawing access to the buffer the compositor is not reading.
pub struct Frame<'a> {
    pub pixels: &'a mut [u32],
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    /// [`stoat_protocol::ARGB8888`]; use opaque alpha for opaque games.
    pub format: u32,
}

/// A native shared-memory window. Dropping it releases its surface mappings.
///
/// The game must redraw the entire frame before `present`, or use
/// `present_damage` so the kernel synchronises pixels outside its next damage.
pub struct GameWindow {
    handle: usize,
    info: SurfaceInfo,
    back: u32,
    buffers_equal: bool,
}

impl GameWindow {
    pub fn create(title: &str, width: u32, height: u32, kind: u32) -> Result<Self> {
        let spec = CreateSpec::new(width, height, kind, title).map_err(|_| Error(-22))?;
        let handle = rt::window_create(&spec)?;
        match rt::surface_map(handle) {
            Ok(info) => Ok(Self { handle, back: info.back, info, buffers_equal: true }),
            Err(error) => {
                let _ = rt::window_destroy(handle);
                Err(error)
            }
        }
    }

    pub fn handle(&self) -> usize {
        self.handle
    }

    pub fn size(&self) -> Size {
        Size::new(self.info.width as i32, self.info.height as i32)
    }

    pub fn frame(&mut self) -> Frame<'_> {
        let address = self.info.addr + u64::from(self.back) * u64::from(self.info.buffer_bytes);
        let length = self.info.stride as usize * self.info.height as usize;
        // SAFETY: surface_map validates two mapped buffers and their extents.
        // `back` is only changed by a successful present/map. The compositor
        // reads the other buffer, and this exclusive borrow prevents another
        // frame/present/remap while the slice is live. A resized old mapping
        // stays mapped until the owner explicitly remaps or destroys it.
        let pixels = unsafe { core::slice::from_raw_parts_mut(address as *mut u32, length) };
        Frame {
            pixels,
            width: self.info.width,
            height: self.info.height,
            stride: self.info.stride as usize,
            format: stoat_protocol::ARGB8888,
        }
    }

    /// Flip a fully redrawn frame without copying it to the retiring buffer.
    /// Returns false if a resize invalidated this frame; redraw at `size()`.
    pub fn present(&mut self) -> Result<bool> {
        self.present_with(Rect::new(0, 0, self.info.width as i32, self.info.height as i32), stoat_protocol::PRESENT_FULL_REDRAW)
    }

    /// Present an incremental frame. The damaged region is mirrored into the
    /// next back buffer, so subsequent incremental drawing starts up to date.
    pub fn present_damage(&mut self, damage: Rect) -> Result<bool> {
        self.present_with(damage, 0)
    }

    fn present_with(&mut self, damage: Rect, flags: u32) -> Result<bool> {
        let damage = damage.intersection(&Rect::new(0, 0, self.info.width as i32, self.info.height as i32));
        if damage.is_empty() {
            return Ok(true);
        }
        if flags == 0 && !self.buffers_equal {
            // A preceding full-redraw flip left two different pictures. Before
            // an incremental flip, restore unchanged pixels from the front
            // while retaining the damage the caller has already drawn.
            self.restore_undamaged(damage);
        }
        let request =
            SurfacePresent { buffer: self.back, flags, x: damage.x as u32, y: damage.y as u32, w: damage.w as u32, h: damage.h as u32 };
        match rt::surface_present(self.handle, &request)? {
            buffer @ (0 | 1) => {
                self.back = buffer as u32;
                self.buffers_equal = flags == 0;
                Ok(true)
            }
            stoat_protocol::SURFACE_STALE => {
                self.remap()?;
                Ok(false)
            }
            _ => Err(Error(-5)),
        }
    }

    fn remap(&mut self) -> Result<()> {
        let info = rt::surface_map(self.handle)?;
        self.back = info.back;
        self.info = info;
        self.buffers_equal = true;
        Ok(())
    }

    fn restore_undamaged(&mut self, damage: Rect) {
        let stride = self.info.stride as usize;
        let length = stride * self.info.height as usize;
        let back = self.info.addr + u64::from(self.back) * u64::from(self.info.buffer_bytes);
        let front = self.info.addr + u64::from(1 - self.back) * u64::from(self.info.buffer_bytes);
        // SAFETY: both ranges are the separately mapped, nonoverlapping
        // validated buffers. The compositor only reads `front`; the exclusive
        // borrow prevents presenting it or exposing `back` while copying.
        let (front, back) = unsafe {
            (core::slice::from_raw_parts(front as *const u32, length), core::slice::from_raw_parts_mut(back as *mut u32, length))
        };
        restore_undamaged(front, back, stride, self.info.width as usize, self.info.height as usize, damage);
    }

    /// Decode an event, adopting the kernel's dimensions before reporting a
    /// resize. The ABI has no hardware event timestamp; callers may timestamp
    /// receipt with `stoat_rt::time_us()`.
    pub fn poll_event(&mut self) -> Result<Option<UiEvent>> {
        let Some(raw) = rt::window_event(self.handle)? else { return Ok(None) };
        let mut event = UiEvent::decode(raw).ok_or(Error(-5))?;
        if matches!(event, UiEvent::Resized(_)) {
            self.remap()?;
            event = UiEvent::Resized(self.size());
        }
        Ok(Some(event))
    }

    pub fn wait(&self, timeout_ms: u64) -> Result<()> {
        rt::gui_wait(self.handle, timeout_ms.min(60_000) as usize)
    }

    pub fn set_title(&self, title: &str) -> Result<()> {
        rt::window_title(self.handle, title)
    }
}

fn restore_undamaged(front: &[u32], back: &mut [u32], stride: usize, width: usize, height: usize, damage: Rect) {
    for y in 0..height {
        let row = y * stride;
        if y < damage.y as usize || y >= damage.bottom() as usize {
            back[row..row + width].copy_from_slice(&front[row..row + width]);
        } else {
            let left = damage.x as usize;
            let right = damage.right() as usize;
            back[row..row + left].copy_from_slice(&front[row..row + left]);
            back[row + right..row + width].copy_from_slice(&front[row + right..row + width]);
        }
    }
}

impl Drop for GameWindow {
    fn drop(&mut self) {
        let _ = rt::window_destroy(self.handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_frame_after_full_redraw_restores_only_undamaged_pixels() {
        let front = [1, 2, 3, 99, 4, 5, 6, 99, 7, 8, 9, 99];
        let mut back = [0; 12];
        back[5] = 42;
        restore_undamaged(&front, &mut back, 4, 3, 3, Rect::new(1, 1, 1, 1));
        assert_eq!(back, [1, 2, 3, 0, 4, 42, 6, 0, 7, 8, 9, 0]);
    }
}
