//! Portable, allocation-light building blocks shared by the TigerOS kernel and
//! its host-side tooling. Everything here is hardware independent so it can be
//! unit-tested on the development machine with `cargo test`.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod acpi;
pub mod align;
pub mod assoc;
pub mod bitmap;
pub mod clock;
pub mod cmdline;
pub mod datetime;
pub mod exec;
pub mod fixedstr;
pub mod human;
pub mod kv;
pub mod lineedit;
pub mod notices;
pub mod ringlog;
pub mod scroll;
pub mod textbuf;
pub mod waitqueue;
