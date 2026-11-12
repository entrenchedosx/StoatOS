//! TigerUI: native software-rendered windows and reusable UI for Ring 3 apps.
#![no_std]
extern crate alloc;

pub use tiger_gfx as gfx;
use tiger_gfx::canvas::{Canvas, Surface};
use tiger_gfx::geom::{Rect, Size};
pub use tiger_input as input;
pub use tiger_protocol as protocol;
use tiger_protocol::{CreateSpec, Event, event_kind};
use tiger_rt::{Error, Result};
/// Clipboard access for the shared controls (the kernel build provides its own).
pub(crate) fn clip_set(text: &str) {
    let _ = tiger_rt::clipboard_set(text);
}
pub(crate) fn clip_get(buffer: &mut [u8]) -> usize {
    tiger_rt::clipboard_get(buffer).unwrap_or(0)
}
pub mod controls;
pub mod dialog;
pub mod picker;
pub mod progress;
pub mod rtfs;
pub mod tabs;
pub mod ui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiEvent {
    Key(input::KeyEvent),
    Pointer(input::PointerEvent),
    PointerLeft,
    FocusChanged(bool),
    Resized(Size),
    Close,
    Overflow(u32),
    /// Desktop settings changed; carries the revision now in force.
    SettingsChanged(u32),
    /// A validated cross-window drag lifecycle event.
    Drag(protocol::DragEvent),
}
impl UiEvent {
    /// Reject unknown and malformed wire events instead of constructing invalid enums.
    pub fn decode(event: Event) -> Option<Self> {
        if event.reserved != 0 {
            return None;
        }
        match event.kind {
            event_kind::KEY => event.decode_key().map(Self::Key),
            event_kind::POINTER => event.decode_pointer().map(Self::Pointer),
            event_kind::POINTER_LEFT => Some(Self::PointerLeft),
            event_kind::FOCUS if event.a == 0 || event.a == 1 => Some(Self::FocusChanged(event.a == 1)),
            event_kind::RESIZE if event.a > 0 && event.b > 0 && protocol::valid_dimensions(event.a as u32, event.b as u32) => {
                Some(Self::Resized(Size::new(event.a, event.b)))
            }
            event_kind::CLOSE => Some(Self::Close),
            event_kind::OVERFLOW => Some(Self::Overflow(event.a as u32)),
            event_kind::SETTINGS if event.a >= 0 => Some(Self::SettingsChanged(event.a as u32)),
            event_kind::DRAG_ENTER
            | event_kind::DRAG_OVER
            | event_kind::DRAG_LEAVE
            | event_kind::DROP
            | event_kind::DRAG_END
            | event_kind::DRAG_CANCEL => event.decode_drag().map(Self::Drag),
            _ => None,
        }
    }
}

/// Where a window's pixels live.
enum Backing {
    /// A private surface in this process's heap, copied to the kernel by
    /// `WINDOW_PRESENT` (the original path, also the fallback).
    Private(Surface),
    /// Two buffers shared with the compositor; see `SURFACE_MAP`.
    Shared(SharedBuffers),
}

/// The mapping `SURFACE_MAP` returned and the buffer currently open for drawing.
struct SharedBuffers {
    info: protocol::SurfaceInfo,
    back: u32,
}

impl SharedBuffers {
    fn size(&self) -> Size {
        Size::new(self.info.width as i32, self.info.height as i32)
    }

    /// The pixels of the buffer the compositor is not reading.
    fn back_pixels(&mut self) -> &mut [u32] {
        let start = self.info.addr + u64::from(self.back) * u64::from(self.info.buffer_bytes);
        let pixels = self.info.stride as usize * self.info.height as usize;
        // SAFETY: the kernel mapped `buffers` buffers of `buffer_bytes` bytes
        // each, user read/write, starting at `addr`, and keeps the mapping until
        // the window is destroyed or mapped again (which replaces `self.info`).
        // `is_consistent` verified that a buffer holds stride * height pixels,
        // and `back` is never the buffer the compositor reads, so nothing else
        // accesses these pixels while the returned borrow lives.
        unsafe { core::slice::from_raw_parts_mut(start as *mut u32, pixels) }
    }
}

/// A native window and its pixels. By default the pixels live in buffers shared
/// with the compositor (no copy per frame); if the kernel cannot provide them
/// the window falls back to a private surface presented by copying. Dropping the
/// object closes the window; the kernel also cleans it on exit.
pub struct Window {
    handle: usize,
    backing: Backing,
}
impl Window {
    /// Creates a window backed by shared buffers when possible.
    pub fn create(title: &str, width: u32, height: u32, kind: u32) -> Result<Self> {
        Self::create_with(title, width, height, kind, true)
    }
    /// Creates a window that always uses a private surface and copying presents.
    pub fn create_private(title: &str, width: u32, height: u32, kind: u32) -> Result<Self> {
        Self::create_with(title, width, height, kind, false)
    }
    fn create_with(title: &str, width: u32, height: u32, kind: u32, prefer_shared: bool) -> Result<Self> {
        let spec = CreateSpec::new(width, height, kind, short_title(title)).map_err(|_| Error(-22))?;
        let handle = tiger_rt::window_create(&spec)?;
        let backing = match prefer_shared.then(|| tiger_rt::surface_map(handle)) {
            Some(Ok(info)) => Backing::Shared(SharedBuffers { info, back: info.back }),
            // No shared buffers (or not wanted): the kernel still holds a
            // private copy for this window, so presenting by copy works.
            _ => match Surface::try_new(width as i32, height as i32) {
                Ok(surface) => Backing::Private(surface),
                Err(_) => {
                    let _ = tiger_rt::window_destroy(handle);
                    return Err(Error(-12));
                }
            },
        };
        Ok(Self { handle, backing })
    }
    pub fn handle(&self) -> usize {
        self.handle
    }
    /// Whether presents use shared buffers rather than copying.
    pub fn is_shared(&self) -> bool {
        matches!(self.backing, Backing::Shared(_))
    }
    pub fn size(&self) -> Size {
        match &self.backing {
            Backing::Private(surface) => surface.size(),
            Backing::Shared(shared) => shared.size(),
        }
    }
    pub fn cancel_close(&self) -> Result<()> {
        tiger_rt::window_cancel_close(self.handle)
    }
    /// A canvas over the pixels to draw the next frame into.
    pub fn canvas(&mut self) -> Canvas<'_> {
        match &mut self.backing {
            Backing::Private(surface) => surface.canvas(),
            Backing::Shared(shared) => {
                let (width, height, stride) = (shared.info.width as i32, shared.info.height as i32, shared.info.stride as usize);
                Canvas::new(shared.back_pixels(), width, height, stride)
            }
        }
    }
    pub fn set_title(&self, title: &str) -> Result<()> {
        tiger_rt::window_title(self.handle, short_title(title))
    }
    /// Adopts the size the kernel now gives the window (after a resize event).
    pub fn resize_surface(&mut self, size: Size) -> Result<()> {
        if !protocol::valid_dimensions(size.w as u32, size.h as u32) {
            return Err(Error(-22));
        }
        match &mut self.backing {
            Backing::Private(surface) => {
                if surface.size() != size {
                    *surface = Surface::try_new(size.w, size.h).map_err(|_| Error(-12))?;
                }
            }
            Backing::Shared(shared) => {
                // The kernel already gave the window a new run; map it and
                // let the old mapping go. The size it reports is the truth.
                let info = tiger_rt::surface_map(self.handle)?;
                *shared = SharedBuffers { info, back: info.back };
            }
        }
        Ok(())
    }
    /// Presents the whole window. The kernel keeps the retiring buffer equal to
    /// the new front one, so a client may draw incrementally.
    pub fn present(&mut self) -> Result<()> {
        let bounds = Rect::new(0, 0, self.size().w, self.size().h);
        self.present_damage(bounds)
    }
    /// Presents the whole window for a client that has just redrawn every pixel:
    /// the kernel skips the buffer-to-buffer copy.
    pub fn present_redrawn(&mut self) -> Result<()> {
        let bounds = Rect::new(0, 0, self.size().w, self.size().h);
        self.present_with(bounds, protocol::PRESENT_FULL_REDRAW)
    }
    /// Presents the damaged rectangle (copying presents send it in bounded tiles).
    pub fn present_damage(&mut self, damage: Rect) -> Result<()> {
        self.present_with(damage, 0)
    }
    fn present_with(&mut self, damage: Rect, flags: u32) -> Result<()> {
        let bounds = Rect::new(0, 0, self.size().w, self.size().h);
        let damage = damage.intersection(&bounds);
        if damage.is_empty() {
            return Ok(());
        }
        match &mut self.backing {
            Backing::Private(surface) => {
                // Copy only damaged rows in bounded tiles. Stride padding counts
                // towards the kernel's transfer bound, avoiding an unbounded
                // interrupt-off copy.
                let stride = surface.width() as usize;
                for tile in Tiles::new(damage, stride) {
                    let start = tile.y as usize * stride + tile.x as usize;
                    let span = (tile.h as usize - 1) * stride + tile.w as usize;
                    tiger_rt::window_present(
                        self.handle,
                        tile.x as u32,
                        tile.y as u32,
                        tile.w as u32,
                        tile.h as u32,
                        stride as u32,
                        &surface.pixels()[start..start + span],
                    )?;
                }
                Ok(())
            }
            Backing::Shared(shared) => {
                let request = protocol::SurfacePresent {
                    buffer: shared.back,
                    flags,
                    x: damage.x as u32,
                    y: damage.y as u32,
                    w: damage.w as u32,
                    h: damage.h as u32,
                };
                match tiger_rt::surface_present(self.handle, &request)? {
                    back @ (0 | 1) => shared.back = back as u32,
                    // The window was resized: nothing was presented, and the
                    // resize event that follows makes `resize_surface` map again.
                    protocol::SURFACE_STALE => {}
                    _ => return Err(Error(-5)),
                }
                Ok(())
            }
        }
    }
    pub fn poll_event(&self) -> Result<Option<UiEvent>> {
        let Some(event) = tiger_rt::window_event(self.handle)? else {
            return Ok(None);
        };
        UiEvent::decode(event).map(Some).ok_or(Error(-5))
    }
    pub fn wait(&self, timeout_ms: u64) -> Result<()> {
        tiger_rt::gui_wait(self.handle, timeout_ms.min(60_000) as usize)
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        let _ = tiger_rt::window_destroy(self.handle);
    }
}

fn short_title(title: &str) -> &str {
    let mut end = title.len().min(protocol::TITLE_CAPACITY - 1);
    while !title.is_char_boundary(end) {
        end -= 1;
    }
    &title[..end]
}

/// Iterator split along rows, preserving the original surface stride.
struct Tiles {
    damage: Rect,
    next_y: i32,
    rows: i32,
}
impl Tiles {
    fn new(damage: Rect, stride: usize) -> Self {
        let max_pixels = protocol::MAX_TRANSFER_BYTES / 4;
        let rows = 1 + (max_pixels.saturating_sub(damage.w as usize) / stride.max(1));
        Self { damage, next_y: damage.y, rows: rows as i32 }
    }
}
impl Iterator for Tiles {
    type Item = Rect;
    fn next(&mut self) -> Option<Rect> {
        if self.next_y >= self.damage.bottom() {
            return None;
        }
        let height = self.rows.min(self.damage.bottom() - self.next_y);
        let tile = Rect::new(self.damage.x, self.next_y, self.damage.w, height);
        self.next_y += height;
        Some(tile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_hd_tiles_are_bounded_and_cover_exactly() {
        let damage = Rect::new(0, 0, 1920, 1080);
        let mut y = 0;
        for tile in Tiles::new(damage, 1920) {
            assert_eq!(tile.y, y);
            assert!(((tile.h - 1) * 1920 + tile.w) * 4 <= protocol::MAX_TRANSFER_BYTES as i32);
            y += tile.h;
        }
        assert_eq!(y, 1080);
    }
    #[test]
    fn narrow_damage_counts_source_stride() {
        let damage = Rect::new(1900, 10, 20, 1000);
        let mut area = 0;
        for tile in Tiles::new(damage, 1920) {
            assert_eq!(tile.x, 1900);
            assert!(((tile.h - 1) * 1920 + tile.w) * 4 <= protocol::MAX_TRANSFER_BYTES as i32);
            area += tile.area();
        }
        assert_eq!(area, damage.area());
    }
    #[test]
    fn malformed_events_do_not_enter_app() {
        let mut event = Event::resize(64, 64);
        assert!(UiEvent::decode(event).is_some());
        event.a = i32::MAX;
        assert!(UiEvent::decode(event).is_none());
        event = Event::focus(true);
        event.reserved = 1;
        assert!(UiEvent::decode(event).is_none());
    }
    #[test]
    fn long_titles_end_on_unicode_boundary() {
        let title = alloc::format!("{}é界", "x".repeat(94));
        assert_eq!(short_title(&title).len(), 94);
        assert_eq!(short_title("Notes"), "Notes");
    }
}
