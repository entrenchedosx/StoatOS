//! System information, formatted for the terminal, Stoat About and `/sys`.
//!
//! Every value comes from the live kernel (boot data, CPU identification, the
//! frame allocator, the heap, the timer); nothing is hard-coded.

use alloc::format;
use alloc::string::String;

use stoat_util::human;

use crate::{arch, boot, memory, time};

/// Machine-readable results of the boot self-tests, for `/sys/selftest`. The
/// kernel log ring is small and rolls over during boot; a test that needs to
/// prove a boot self-test ran must not depend on finding its line in `dmesg`.
static SELFTESTS: crate::sync::SpinLock<Option<String>> = crate::sync::SpinLock::new("selftests", None);

/// Records one successful boot self-test. Called only after the check passed.
pub fn record_selftest(name: &str, detail: &str) {
    let mut tests = SELFTESTS.lock();
    let text = tests.get_or_insert_with(String::new);
    text.push_str(name);
    text.push_str(" ok");
    if !detail.is_empty() {
        text.push_str(": ");
        text.push_str(detail);
    }
    text.push('\n');
}

pub fn selftest_text() -> String {
    SELFTESTS.lock().clone().unwrap_or_default()
}

/// Compile-time build description.
pub struct Build;

impl Build {
    pub const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    pub const GIT_COMMIT: &'static str = env!("STOATOS_GIT_COMMIT");
    pub const GIT_STATE: &'static str = env!("STOATOS_GIT_DIRTY");
    pub const RUSTC: &'static str = env!("STOATOS_RUSTC");
    pub const PROFILE: &'static str = env!("STOATOS_PROFILE");
    pub const TARGET: &'static str = env!("STOATOS_TARGET");

    /// `abc123 (clean)`
    pub fn revision() -> String {
        format!("{} ({})", Self::GIT_COMMIT, Self::GIT_STATE)
    }
}

/// How applications run, for Stoat About.
pub fn applications() -> &'static str {
    if cfg!(feature = "legacy-desktop") {
        "compatibility mode: apps run in the kernel"
    } else {
        "Ring 3 processes; compositor and drivers in kernel"
    }
}

/// One-line version string.
pub fn version_line() -> String {
    format!("StoatOS {} ({}) x86_64, built with {}", Build::VERSION, Build::revision(), Build::RUSTC)
}

pub fn os_release() -> String {
    format!(
        "NAME=\"StoatOS\"\nVERSION=\"{}\"\nID=stoatos\nPRETTY_NAME=\"StoatOS {}\"\nBUILD_ID=\"{}\"\nBUILD_PROFILE=\"{}\"\nBUILD_TARGET=\"{}\"\nHOME_URL=\"https://github.com/entrenchedosx/StoatOS\"\nLICENSE=\"{}\"\nABI_VERSION=\"{}.{}\"\n",
        Build::VERSION,
        Build::VERSION,
        Build::revision(),
        Build::PROFILE,
        Build::TARGET,
        env!("CARGO_PKG_LICENSE"),
        stoat_protocol::abi::ABI_MAJOR,
        stoat_protocol::abi::ABI_MINOR,
    )
}

pub fn uptime_text() -> String {
    let secs = time::uptime_ms() / 1000;
    format!(
        "{} seconds ({})\ntimer ticks: {} at {} Hz\nlost timer ticks recovered from the TSC: {} ms\n",
        secs,
        human::duration(secs),
        time::ticks(),
        time::tick_hz(),
        time::lost_tick_micros() / 1000
    )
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

/// Where physical memory went, by owner, with whatever is not accounted for.
pub fn memory_report_text() -> String {
    use crate::accounting as acct;
    const KIB: u64 = 1024;
    let frames = memory::frames::stats();
    let page = memory::layout::PAGE_SIZE;
    let heap = memory::heap::stats();
    let used_kib = (frames.total_frames - frames.free_frames) * page / KIB;
    let tasks = crate::process::frames_by_task();
    let process_kib = memory::user::user_frames() * page / KIB;
    let (gui_bytes, gui_windows) = crate::gui::surface_totals();
    let gui_kib = gui_bytes as u64 / KIB;
    let wm_kib = acct::get(&acct::WM_BACKING_BYTES) / KIB;
    let glass_cache_kib = acct::get(&acct::WM_GLASS_CACHE_BYTES) / KIB;
    let fixed_kib = acct::get(&acct::DESKTOP_FIXED_BYTES) / KIB;
    let heap_kib = heap.size / KIB;
    let mut text = format!(
        "usable_kib={}\nframes_total={}\nframes_free={}\nframes_min_free={}\nframes_used_kib={used_kib}\n",
        frames.usable_bytes / KIB,
        frames.total_frames,
        frames.free_frames,
        frames.min_free_frames,
    );
    text += &format!("frames_deferred_tlb={}\n", memory::frames::deferred_count());
    text += &format!(
        "kernel_heap_kib={heap_kib}\nkernel_heap_used_kib={}\nkernel_heap_peak_kib={}\nkernel_heap_failures={}\n",
        heap.used / KIB,
        heap.peak / KIB,
        heap.failures
    );
    text += &format!("process_frames_kib={process_kib}\nprocesses_listed={}\n", tasks.len());
    for (pid, name, count) in &tasks {
        text += &format!("process pid={pid} name={name} frames={count} kib={}\n", *count as u64 * page / KIB);
    }
    text += &format!(
        "gui_server_surface_kib={gui_kib}\ngui_windows={gui_windows}\nwm_backing_kib={wm_kib}\nwm_glass_cache_kib={glass_cache_kib}\ndesktop_fixed_kib={fixed_kib}\n"
    );
    text += &format!(
        "initramfs_module_kib={}\ninitramfs_reclaimed_kib={}\n",
        acct::get(&acct::INITRAMFS_BYTES) / KIB,
        acct::get(&acct::RECLAIMED_MODULE_BYTES) / KIB
    );
    // Everything in the heap is already counted by its frames; processes own
    // their frames outright. The remainder is the kernel image, the frame
    // bitmap, DMA arenas, page tables of the kernel and similar.
    let accounted = heap_kib + process_kib;
    text += &format!("accounted_kib={accounted}\nunaccounted_kib={}\n", used_kib.saturating_sub(accounted));
    text
}

/// Short block-device inventory for the System panel.
pub fn block_summary() -> String {
    crate::drivers::block::summary()
}

/// Short USB input-device inventory for the System panel.
pub fn usb_summary() -> String {
    crate::drivers::xhci::summary()
}

pub fn cpuinfo_text() -> String {
    let c = arch::cpu::info();
    let f = c.features;
    let detected = crate::acpi::platform().map_or(1, |platform| platform.enabled_processors().max(1));
    let online = crate::arch::smp::online_count();
    let flag = |on: bool, name: &str| if on { format!("{name} ") } else { String::new() };
    format!(
        "Vendor:       {}\nModel name:   {}\nFamily:       {}\nModel:        {}\nStepping:     {}\nAddress bits: {} physical, {} virtual\nProcessors detected: {detected}\nProcessors online:   {online}{}\nFeatures:     {}{}{}{}{}{}{}{}{}{}{}\nProtections:  W^X NX stack-guards SMEP={} SMAP={} (CR4={:#x})\nHypervisor:   {}\n",
        c.vendor(),
        c.brand(),
        c.family,
        c.model,
        c.stepping,
        c.physical_address_bits,
        c.virtual_address_bits,
        if online <= 1 { " (single CPU)" } else { " (scheduler active on every online CPU)" },
        flag(f.tsc, "tsc"),
        flag(f.invariant_tsc, "tsc_invariant"),
        flag(f.pat, "pat"),
        flag(f.nx, "nx"),
        flag(f.apic, "apic"),
        flag(f.x2apic, "x2apic"),
        flag(f.sse2, "sse2"),
        flag(f.huge_pages_1g, "pdpe1gb"),
        flag(f.rdrand, "rdrand"),
        flag(f.smep, "smep"),
        flag(f.smap, "smap"),
        if f.smep && arch::cpu::cr4() & (1 << 20) != 0 {
            "on"
        } else if f.smep {
            "detected-but-off"
        } else {
            "unsupported"
        },
        if f.smap && arch::cpu::cr4() & (1 << 21) != 0 {
            "on"
        } else if f.smap {
            "detected-but-off"
        } else {
            "unsupported"
        },
        arch::cpu::cr4(),
        if f.hypervisor { "yes" } else { "no" },
    )
}

/// Short online/ detected CPU count for the About panel.
pub fn cpu_summary() -> String {
    crate::arch::smp::summary()
}

/// Per-CPU scheduling-event counters for the About panel.
pub fn cpu_tick_summary() -> String {
    crate::arch::smp::tick_summary()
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
        "Bootloader:      {} {}\nFirmware:        {}\nLimine base rev: {}\nHHDM offset:     {:#x}\nKernel virtual:  {:#x}\nKernel physical: {:#x}\nACPI RSDP:       {}\nInitramfs:       {}\nBoot time (RTC): {}\nTSC frequency:   {}\n",
        b.bootloader_name(),
        b.bootloader_version(),
        b.firmware.name(),
        b.base_revision,
        b.hhdm_offset,
        b.kernel_virtual_base,
        b.kernel_physical_base,
        b.rsdp.map_or(String::from("none"), |a| format!("{a:#x}")),
        b.initramfs.map_or(String::from("none"), |i| format!("{} bytes", i.len())),
        b.boot_unix_time.map_or(String::from("unknown"), |t| {
            let d = stoat_util::datetime::DateTime::from_unix(t);
            format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC", d.year, d.month, d.day, d.hour, d.minute, d.second)
        }),
        b.tsc_hz.map_or(String::from("not reported"), |hz| format!("{}.{:02} MHz", hz / 1_000_000, hz / 10_000 % 100)),
    )
}

/// The physical memory map as handed over by the bootloader.
pub fn memmap_text() -> String {
    let mut out = String::from("      start - end (exclusive)           size  type\n");
    for r in boot::info().memory_map.regions() {
        out.push_str(&format!("{:#014x} - {:#014x}  {:>9}  {}\n", r.base, r.end(), human::bytes(r.length), r.kind.name()));
    }
    out
}

/// Compositor statistics.
pub fn render_text() -> String {
    let s = crate::display::stats();
    let mut text = format!(
        "Frames presented:  {}\nPixels presented:  {}\nTime composing:    {} ms total\nAverage frame:     {} ms\nSlowest frame:     {} ms\nLast frame:        {} ms\nTimer resolution:  1 ms\n",
        s.frames,
        s.pixels_presented,
        s.total_ms,
        s.total_ms.checked_div(s.frames).unwrap_or(0),
        s.max_ms,
        s.last_ms,
    );
    text.push_str(&crate::process::scheduling_samples());
    text
}

/// Interrupt and input statistics.
pub fn interrupts_text() -> String {
    let mut out = String::from("IRQ  count      device\n");
    for (irq, device) in [(0u8, "PIT timer"), (1, "PS/2 keyboard"), (12, "PS/2 mouse")] {
        out.push_str(&format!("{irq:<4} {:<10} {device}\n", arch::interrupts::irq_count(irq)));
    }
    out.push_str(&format!(
        "\nspurious PIC interrupts: {}\nbreakpoint exceptions:   {}\ninput events queued:     {}\ninput events dropped:    {}\n",
        arch::interrupts::spurious_count(),
        arch::interrupts::breakpoint_count(),
        crate::input::total(),
        crate::input::dropped(),
    ));
    out.push('\n');
    out.push_str(&arch::apic::ioapic_text());
    out.push_str(&arch::interrupts::ioapic_counts_text());
    out
}

/// The retained kernel log as text.
pub fn kernel_log_text() -> String {
    let mut bytes = alloc::vec::Vec::new();
    crate::log::read_ring(|chunk| bytes.extend_from_slice(chunk));
    String::from_utf8_lossy(&bytes).into_owned()
}
