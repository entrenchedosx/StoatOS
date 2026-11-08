//! `cargo xtask stress`: a bounded desktop soak made of real guest runs.
//!
//! Each step boots the actual image and drives it through emulated hardware,
//! one QEMU at a time so no two runs share a writable disk. The graphical suite
//! covers sustained 16 MiB I/O with continuous input, memory/process-table/
//! surface exhaustion and recovery, client flooding, clipboard and drag paths;
//! the full-HD pass allocates and tears down 1920x1080 surfaces, which is the
//! largest graphics allocation the desktop makes.
//!
//! This is deliberately a composition of proven scenarios rather than a new
//! scripted guest: every assertion already existed and none is weakened here.

use std::time::Instant;

use crate::smoke;
use crate::util::Result;

pub fn run(opts: &crate::Options) -> Result<()> {
    let started = Instant::now();
    let memory = opts.memory_mib.unwrap_or(512);

    println!("[stress] 1/2 graphical suite at {memory} MiB: I/O under input, exhaustion, flooding, clipboard");
    let mut suite = crate::opts_for_smoke(opts, true);
    suite.reboot = false;
    smoke::run(&suite)?;

    println!("[stress] 2/2 full-HD surfaces: allocate, compose and tear down at 1920x1080");
    let mut full_hd = crate::opts_for_smoke(opts, true);
    full_hd.visual = true;
    full_hd.resolution = Some((1920, 1080));
    smoke::run(&full_hd)?;

    println!("[stress] PASS: both steps completed in {:.1}s", started.elapsed().as_secs_f64());
    Ok(())
}
