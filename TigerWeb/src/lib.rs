//! # TigerWeb
//!
//! A pure-Rust browser engine and host-side browser for TigerOS.
//!
//! ```text
//! URL/HTML
//!   |  tigerweb-html      tokenizer + tree builder
//!   v
//! DOM (tigerweb-dom)
//!   |  tigerweb-css       selectors + cascade + inheritance
//!   v
//! computed styles
//!   |  tigerweb-layout    block flow + text wrapping
//!   v
//! layout tree
//!   |  tigerweb-render    display list + software rasteriser
//!   v
//! RGBA surface -> host window / TigerOS framebuffer
//! ```
//!
//! Networking (`tigerweb-net`) and platform access (`tigerweb-platform`) are
//! behind traits so the engine can be ported to TigerOS without rewriting the
//! parsing, style, layout or paint layers.
//!
//! ## Honest scope
//!
//! This is a foundation milestone, not a modern web browser: there is no
//! JavaScript, no full HTML5 tree construction and no complete CSS. External
//! stylesheets are fetched and participate in the cascade; `<img src>` PNGs are
//! fetched, decoded and painted as block-level replaced boxes. Only a narrow
//! resource subset is implemented. See `README.md`, `docs/architecture.md` and
//! `docs/security.md` for the exact boundaries.

pub use tigerweb_core as core;
pub use tigerweb_css as css;
pub use tigerweb_dom as dom;
pub use tigerweb_html as html;
pub use tigerweb_layout as layout;
pub use tigerweb_net as net;
pub use tigerweb_platform as platform;
pub use tigerweb_render as render;
pub use tigerweb_security as security;
pub use tigerweb_url as url;

mod engine;

pub use engine::{Engine, EngineConfig, EngineError, FetchedResource, LinkHit, Page, ResourceKind};

/// Semantic version of the TigerWeb workspace.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
