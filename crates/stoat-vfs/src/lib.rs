//! StoatOS virtual filesystem layer.
//!
//! * [`path`] – normalisation and splitting of absolute paths
//! * [`fs`] – the [`FileSystem`](fs::FileSystem) trait and common types
//! * [`ramfs`] – an in-memory read/write filesystem
//! * [`genfs`] – a read-only filesystem whose files are generated on demand
//! * [`tar`] – ustar archive reader/writer used for the initial RAM filesystem
//! * [`vfs`] – the mount table that stitches filesystems into one namespace
//!
//! Everything is `no_std` + `alloc` and hardware independent, so it is
//! unit-tested on the host and reused by the image-building tooling.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod cowfs;
pub mod error;
pub mod fs;
pub mod genfs;
pub mod identity;
pub mod path;
pub mod ramfs;
pub mod snapshot;
pub mod tar;
pub mod vfs;
pub mod zip;

pub use error::{Result, VfsError};
pub use fs::{DirEntry, FileSystem, Metadata, NodeKind, SpaceInfo};
pub use vfs::Vfs;
