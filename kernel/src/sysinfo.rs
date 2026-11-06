//! System information, formatted for the terminal, Tiger About and `/sys`.
//!
//! Every value comes from the live kernel (boot data, CPU identification, the
//! frame allocator, the heap, the timer); nothing is hard-coded.

use alloc::format;
use alloc::string::String;

use tiger_util::human;

use crate::{arch, boot, memory, time};

/// Compile-time build description.
pub struct Build;

impl Build {
    pub const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    pub const GIT_COMMIT: &'static str = env!("TIGEROS_GIT_COMMIT");
    pub const GIT_STATE: &'static str = env!("TIGEROS_GIT_DIRTY");
    pub const RUSTC: &'static str = env!("TIGEROS_RUSTC");
    pub const PROFILE: &'static str = env!("TIGEROS_PROFILE");
    pub const TARGET: &'static str = env!("TIGEROS_TARGET");

    /// `abc123 (clean)`
    pub fn revision() -> String {
        format!("{} ({})", Self::GIT_COMMIT, Self::GIT_STATE)
    }
}

/// One-line version string.
pub fn version_line() -> String {
    format!("TigerOS {} ({}) x86_64, built with {}", Build::VERSION, Build::revision(), Build::RUSTC)
}

pub fn os_release() -> String {
    format!(
        "NAME=\"TigerOS\"\nVERSION=\"{}\"\nID=tigeros\nPRETTY_NAME=\"TigerOS {}\"\nBUILD_ID=\"{}\"\nHOME_URL=\"https://github.com/tigeros/tigeros\"\n",
        Build::VERSION,
        Build::VERSION,
        Build::revision()
    )
}

pub fn uptime_text() -> String {
    let secs = time::uptime_ms() / 1000;
    format!("{} seconds ({})\ntimer ticks: {} at {} Hz\n", secs, human::duration(secs), time::ticks(), time::tick_hz())
}

pub fn meminfo_text() -> String {
    let m = memory::stats();
    let frame = memory::layout::PAGE_SIZE;
    format!(
        "Usable RAM:       {}\nFrame size:       {} bytes\nFrames total:     {}\nFrames free:      {} ({})\nFrames used:      {} ({})\nHeap committed:   {}\nHeap in use:      {}\nHeap peak:        {}\nHeap allocations: {}\nHeap failures:    {}\n",
        human::bytes(m.usable_bytes),
        frame,
        m.total_frames,
        m.free_frames,
        human::bytes(m.free_frames * frame),
        m.total_frames - m.free_frames,
        human::bytes(m.used_bytes()),
        human::bytes(m.heap_size),
        human::bytes(m.heap_used),
        human::bytes(m.heap_peak),
        m.heap_allocs,
        m.heap_failures,
    )
}

pub fn cpuinfo_text() -> String {
    let c = arch::cpu::info();
    let f = c.features;
    let flag = |on: bool, name: &str| if on { format!("{name} ") } else { String::new() };
    format!(
        "Vendor:       {}\nModel name:   {}\nFamily:       {}\nModel:        {}\nStepping:     {}\nAddress bits: {} physical, {} virtual\nFeatures:     {}{}{}{}{}{}{}{}\nHypervisor:   {}\n",
        c.vendor(),
        c.brand(),
        c.family,
        c.model,
        c.stepping,
        c.physical_address_bits,
        c.virtual_address_bits,
        flag(f.tsc, "tsc"),
        flag(f.pat, "pat"),
        flag(f.nx, "nx"),
        flag(f.apic, "apic"),
        flag(f.x2apic, "x2apic"),
        flag(f.sse2, "sse2"),
        flag(f.huge_pages_1g, "pdpe1gb"),
        flag(f.rdrand, "rdrand"),
        if f.hypervisor { "yes" } else { "no" },
    )
}

pub fn display_text() -> String {
    match boot::info().framebuffer {
        Some(fb) => format!(
            "Framebuffer:  {}x{}, {} bpp, pitch {} bytes\nChannels:     R{}@{} G{}@{} B{}@{}\nMemory:       {} (write-combined)\nBuffering:    back buffer + dirty-rectangle presentation\n",
            fb.width,
            fb.height,
            fb.bits_per_pixel,
            fb.pitch,
            fb.red.size,
            fb.red.shift,
            fb.green.size,
            fb.green.shift,
            fb.blue.size,
            fb.blue.shift,
            human::bytes(fb.byte_len() as u64),
        ),
        None => String::from("No framebuffer\n"),
    }
}

pub fn boot_text() -> String {
    let b = boot::info();
    format!(
        "Bootloader:     {} {}\nFirmware:       {}\nLimine base rev {}\nHHDM offset:    {:#x}\nKernel virtual: {:#x}\nKernel physical:{:#x}\nACPI RSDP:      {}\nInitramfs:      {}\n",
        b.bootloader_name,
        b.bootloader_version,
        b.firmware.name(),
        b.base_revision,
        b.hhdm_offset,
        b.kernel_virtual_base,
        b.kernel_physical_base,
        b.rsdp.map_or(String::from("none"), |a| format!("{a:#x}")),
        b.initramfs.map_or(String::from("none"), |i| format!("{} bytes", i.len())),
    )
}

/// The retained kernel log as text.
pub fn kernel_log_text() -> String {
    let mut bytes = alloc::vec::Vec::new();
    crate::log::read_ring(|chunk| bytes.extend_from_slice(chunk));
    String::from_utf8_lossy(&bytes).into_owned()
}
