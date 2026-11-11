//! # tigerweb-core
//!
//! Small, dependency-free primitives shared by every TigerWeb crate:
//! geometry, colours, decoded RGBA images, limits and text metrics.
//!
//! The crate deliberately contains no I/O, no platform code and no global
//! state so that it can be compiled unchanged for TigerOS. Everything in here
//! is `no_std`-friendly in spirit (no allocation-heavy APIs), although the
//! crates above it do use `std`.
//!
//! Units: all geometry is in **CSS pixels** (`CssPx = f32`), with the origin at
//! the top-left of the viewport and `y` growing downwards. Nothing in the
//! engine stores device pixels; conversion happens only at the graphics
//! backend boundary.

pub mod color;
pub mod geometry;
pub mod image;
pub mod limits;
pub mod text;

pub use color::Color;
pub use geometry::{CssPx, Edges, Point, Rect, Size, Viewport};
pub use image::ImageData;
pub use limits::{LimitExceeded, LimitKind, ResourceLimits};
pub use text::TextMeasurer;
