//! `cargo xtask adversarial`: the continuous fault-resilience gate.
//!
//! It does not replace the focused feature gates. It runs the three layers a
//! hostile-input change can break:
//!
//! 1. all host unit/property tests, including the browser's malformed-input
//!    tests and the 20,000-line SpiderMonkey protocol corpus;
//! 2. the deterministic host fuzzer over HTML/CSS/layout/SVG, PNG, URL/HTTP,
//!    the JS bridge protocol, DNS, ELF/tar/package and COWFS/snapshot metadata;
//! 3. the guest `ff-sandbox`/`ff-stress` suite, which proves the kernel actually
//!    enforces the content-process policy (root, network, clipboard, windows,
//!    spawn/fork, quotas and process isolation).
//!
//! The browser's own content-process regression is `cargo xtask browser`; it
//! needs the 18 MiB SpiderMonkey fixture and is intentionally a separate,
//! longer gate.

use std::process::Command;

use crate::ffoundation;
use crate::util::{self, Result, err};

pub fn run(opts: &crate::Options) -> Result<()> {
    if opts.fault.is_some() {
        return err("adversarial does not take --fault; run `cargo xtask gui-fault` or `disk-fault` separately");
    }
    println!("adversarial: host unit and property tests");
    crate::test()?;

    let rounds = std::env::var("TIGER_ADVERSARIAL_ROUNDS").unwrap_or_else(|_| String::from("20000"));
    println!("adversarial: deterministic host fuzzing ({rounds} rounds)");
    let mut command = Command::new(util::cargo());
    command.current_dir(util::repo_root()).args([
        "run",
        "--release",
        "--manifest-path",
        "tools/hostfuzz/Cargo.toml",
        "--",
        "--rounds",
        &rounds,
    ]);
    util::run(&mut command)?;

    println!("adversarial: guest sandbox, IPC and stress suite");
    ffoundation::run(&ffoundation::Options {
        release: opts.release,
        tcg: opts.tcg,
        memory_mib: opts.memory_mib.unwrap_or(1024),
        data_mib: opts.data_mib.unwrap_or(128),
    })?;

    println!("adversarial: PASS (host fuzz, guest sandbox and stress suites)");
    Ok(())
}
