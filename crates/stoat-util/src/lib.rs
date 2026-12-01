//! Portable, allocation-light building blocks shared by the StoatOS kernel and
//! its host-side tooling. Everything here is hardware independent so it can be
//! unit-tested on the development machine with `cargo test`.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

/// The kernel's DNS codec is pure and has no kernel dependencies; the kernel
/// binary has no test harness, so its unit tests run from here (TOS-1.2-T1).
#[cfg(test)]
#[path = "../../../kernel/src/net/dns.rs"]
mod kernel_dns;

/// Device register-layout arithmetic is pure; the kernel binary has no test
/// harness, so its boundary tests run with the shared utility crate.
#[cfg(test)]
#[path = "../../../kernel/src/drivers/bounds.rs"]
mod kernel_driver_bounds;

pub mod acpi;
pub mod align;
pub mod assoc;
pub mod bitmap;
pub mod calc;
pub mod clock;
pub mod cmdline;
pub mod datetime;
pub mod disk;
pub mod dockpins;
pub mod exec;
pub mod field;
pub mod fixedstr;
pub mod human;
pub mod kv;
pub mod lineedit;
pub mod notices;
pub mod random;
pub mod ringlog;
pub mod scroll;
pub mod selftest;
pub mod textbuf;
pub mod textsel;
pub mod waitqueue;
