//! TigerUI: native software-rendered windows and reusable UI for Ring 3 apps.
#![no_std]
extern crate alloc;

pub use tiger_gfx as gfx;
use tiger_gfx::canvas::Surface;
use tiger_gfx::geom::{Rect, Size};
pub use tiger_input as input;
pub use tiger_protocol as protocol;
use tiger_protocol::{CreateSpec, Event, event_kind};
use tiger_rt::{Error, Result};
pub mod controls;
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
            _ => None,
        }
    }
}

/// A private userspace pixel surface and its process-owned compositor handle.
/// Dropping the object closes the window; the kernel also cleans it on exit.
pub struct Window {
    handle: usize,
    surface: Surface,
}
impl Window {
    pub fn create(title: &str, width: u32, height: u32, kind: u32) -> Result<Self> {
        let spec = CreateSpec::new(width, height, kind, short_title(title)).map_err(|_| Error(-22))?;
        let surface = Surface::try_new(width as i32, height as i32).map_err(|_| Error(-12))?;
        let handle = tiger_rt::window_create(&spec)?;
        Ok(Self { handle, surface })
    }
    pub fn handle(&self) -> usize {
        self.handle
    }
    pub fn cancel_close(&self) -> Result<()> {
        tiger_rt::window_cancel_close(self.handle)
    }
    pub fn surface(&self) -> &Surface {
        &self.surface
    }
    pub fn surface_mut(&mut self) -> &mut Surface {
        &mut self.surface
    }
    pub fn set_title(&self, title: &str) -> Result<()> {
        tiger_rt::window_title(self.handle, short_title(title))
    }
    pub fn resize_surface(&mut self, size: Size) -> Result<()> {
        if !protocol::valid_dimensions(size.w as u32, size.h as u32) {
            return Err(Error(-22));
        }
        if self.surface.size() != size {
            self.surface = Surface::try_new(size.w, size.h).map_err(|_| Error(-12))?;
        }
        Ok(())
    }
    pub fn present(&self) -> Result<()> {
        self.present_damage(self.surface.bounds())
    }
    /// Copy only damaged rows in bounded tiles. Stride padding counts towards
    /// the kernel's transfer bound, avoiding an unbounded interrupt-off copy.
    pub fn present_damage(&self, damage: Rect) -> Result<()> {
        let damage = damage.intersection(&self.surface.bounds());
        if damage.is_empty() {
            return Ok(());
        }
        let stride = self.surface.width() as usize;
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
                &self.surface.pixels()[start..start + span],
            )?;
        }
        Ok(())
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
