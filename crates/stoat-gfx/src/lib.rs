//! StoatOS software graphics library.
//!
//! A small, dependency-free 2-D rendering stack built for a CPU-rendered
//! desktop. It is `no_std`, uses only integer arithmetic, and is fully
//! unit-tested on the host.
//!
//! * [`geom`] – points, rectangles and damage [`Region`](geom::Region)s
//! * [`color`] – ARGB colours and alpha compositing
//! * [`canvas`] – [`Surface`](canvas::Surface) pixel buffers and the clipped
//!   [`Canvas`](canvas::Canvas) every drawing operation goes through
//! * [`shape`] – anti-aliased rounded rectangles, circles, lines and polygons
//! * [`glass`] – frosted glass: blurred, tinted copies of the canvas behind a surface
//! * [`shadow`] – separable soft box shadows
//! * [`font`] – pre-rasterised Inter and JetBrains Mono faces and text drawing
//! * [`jpeg`] – the bounded baseline JPEG decoder shared with the Image Viewer,
//!   the PDF reader and the photographic wallpapers

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod canvas;
pub mod color;
pub mod font;
pub mod geom;
pub mod glass;
#[cfg(feature = "jpeg")]
pub mod jpeg;
pub mod liquid;
pub mod pixel;
pub mod shadow;
pub mod shape;
pub mod spring;
pub mod trig;

/// The generated font faces (see `build.rs`), e.g. [`fonts::INTER_REGULAR_13`].
#[allow(missing_docs)]
pub mod fonts {
    use crate::font::{FontFace, Glyph};
    include!(concat!(env!("OUT_DIR"), "/fonts.rs"));
}

/// Coordinates from the editable StoatOS symbol.
pub mod brand {
    include!(concat!(env!("OUT_DIR"), "/brand.rs"));
}

pub use canvas::{Canvas, Paint, Surface};
pub use color::Color;
pub use font::{Align, FontFace};
pub use geom::{Point, Rect, Region, Size};
pub use glass::{GlassParams, GlassScratch};
pub use liquid::{Hotspot, Lens, Lighting, LiquidParams};
pub use shadow::BoxShadow;
