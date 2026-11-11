//! # tigerweb-render
//!
//! Rendering is split into a backend-independent display list and a portable
//! software rasteriser.
//!
//! ```text
//! layout tree --paint--> DisplayList --rasterize--> RGBA Surface
//! ```
//!
//! The display list contains only rectangles, text runs and clip operations in
//! CSS pixels. A TigerOS framebuffer backend can consume the same list (or the
//! surface pixels) without touching layout or painting code.
//!
//! Text uses a bundled 5x7 bitmap font with real per-glyph metrics. It is
//! deliberately simple: ASCII only, no hinting, no kerning, no shaping and no
//! Unicode fallback beyond a replacement box. Those are documented limits, not
//! hidden behaviour.

mod display_list;
mod font;
mod paint;
mod raster;

pub use display_list::{DisplayCommand, DisplayList};
pub use font::BitmapFont;
pub use paint::{build_display_list, build_display_list_with_background, paint_tree};
pub use raster::{rasterize, rasterize_overlay, Surface};
pub use tigerweb_layout::ScrollState;
