//! Portable, allocation-light building blocks shared by the TigerOS kernel and
//! its host-side tooling. Everything here is hardware independent so it can be
//! unit-tested on the development machine with `cargo test`.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod bitmap;
pub mod datetime;
pub mod fixedstr;
pub mod ringlog;
