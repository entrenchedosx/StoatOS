//! StoatOS kernel.
//!
//! A small, modular monolithic x86-64 kernel written in Rust. It is booted by
//! Limine, owns its page tables and heap, drives PS/2 input and the boot
//! framebuffer directly, and schedules isolated Ring 3 ELF programs alongside
//! the kernel-resident Stoat Desktop and its original applications.

#![no_std]
#![no_main]

extern crate alloc;

mod accounting;
mod acpi;
mod apps;
mod arch;
mod audio;
#[cfg(feature = "bench")]
mod bench;
mod boot;
/// Network shim for the shared browser engine; only the legacy in-kernel
/// browser compiles it. Ring 3 has its own implementation.
#[cfg(feature = "legacy-desktop")]
mod browser_audio;
#[cfg(feature = "legacy-desktop")]
mod browser_net;
mod clipboard;
fn clip_set(text: &str) {
    clipboard::set(text);
}
fn clip_get(buffer: &mut [u8]) -> usize {
    let text = clipboard::get();
    let n = text.len().min(buffer.len());
    buffer[..n].copy_from_slice(&text.as_bytes()[..n]);
    n
}
#[path = "../../crates/stoat-ui/src/controls.rs"]
mod controls;
mod desktop;
#[path = "../../crates/stoat-ui/src/dialog.rs"]
mod dialog;
mod display;
mod drag;
mod drivers;
mod fatal;
mod faults;
mod fs;
#[cfg(feature = "glass-cache-check")]
mod glass_check;
mod gui;
mod input;
mod installer;
mod latency;
mod log;
mod memory;
mod net;
mod panic;
mod panic_screen;
mod pci;
#[path = "../../crates/stoat-ui/src/picker.rs"]
mod picker;
mod power;
mod process;
mod provision;
mod random;
mod sync;
mod sysinfo;
mod time;
mod ui;
mod wm;

use alloc::format;
use alloc::vec::Vec;

use display::Display;
use stoat_gfx::geom::{MAX_REGION_RECTS, Rect};
use wm::SystemAction;

/// Kernel entry, called from `_start` on the boot stack with interrupts disabled.
pub extern "C" fn kernel_main() -> ! {
    arch::serial::init();
    log::info!("kernel", "StoatOS {} starting (git {} {})", sysinfo::Build::VERSION, sysinfo::Build::GIT_COMMIT, sysinfo::Build::GIT_STATE);

    let boot = boot::init();
    memory::set_hhdm_offset(boot.hhdm_offset);
    log::info!(
        "boot",
        "{} {} via {}, Limine base revision {}, HHDM {:#x}",
        boot.bootloader_name(),
        boot.bootloader_version(),
        boot.firmware.name(),
        boot.base_revision,
        boot.hhdm_offset
    );
    let kernel_slide = boot.kernel_virtual_base.wrapping_sub(memory::layout::KERNEL_LINK_BASE);
    log::info!(
        "boot",
        "KASLR: kernel base {:#x} physical {:#x} slide {:#x}",
        boot.kernel_virtual_base,
        boot.kernel_physical_base,
        kernel_slide
    );

    let cpu = arch::cpu::init();
    log::info!("cpu", "{} ({}), family {} model {} stepping {}", cpu.brand(), cpu.vendor(), cpu.family, cpu.model, cpu.stepping);

    arch::gdt::init();
    arch::idt::init();
    let before = arch::interrupts::breakpoint_count();
    // SAFETY: int3 is handled by the breakpoint handler installed just above.
    unsafe { core::arch::asm!("int3") };
    assert_eq!(arch::interrupts::breakpoint_count(), before + 1, "breakpoint exception was not handled");
    log::info!("selftest", "exceptions: ok (GDT, TSS, IDT loaded; breakpoint handled and resumed)");

    memory::init(boot);
    acpi::init();
    pci::init();
    arch::apic::init_ioapics();
    memory::selftest::run();
    let bounds_ok = drivers::bounds::selftest();
    log::info!(
        "selftest",
        "driver MMIO bounds: {} (hostile NVMe stride and xHCI capability windows rejected)",
        if bounds_ok { "PASS" } else { "FAIL" }
    );
    assert!(bounds_ok, "driver MMIO bounds selftest failed");
    process::local::selftest();
    time::calibrate_tsc();
    // Real storage discovery runs after the clock is calibrated because AHCI
    // command timeouts use wall-clock deadlines.
    drivers::ahci::init();
    drivers::nvme::init();
    drivers::xhci::init();
    // Audio is a leaf device: the codec is programmed and its bus-master ring
    // is armed here, and the timer tick refills it once playback starts.
    drivers::ac97::init();
    if audio::present() {
        let info = audio::info();
        log::info!(
            "audio",
            "AC'97 output ready: {} Hz, {} channels, volume {}%, {}",
            info.rate,
            info.channels,
            info.volume,
            if info.muted { "muted" } else { "unmuted" }
        );
    }

    let files = fs::init(boot.initramfs, boot.browser_package);
    log::info!("vfs", "root filesystem ready ({files} files from the initramfs)");

    arch::pic::init();
    time::init();
    random::init();
    let apic = arch::apic::init_virtual_wire();
    log::info!("apic", "local APIC {:?}, id {}, version {:#x}", apic.mode, apic.id, apic.version);
    arch::smp::init_bsp();
    let aps = if boot::cmdline().split_whitespace().any(|arg| arg == "nosmp") {
        let parked = arch::smp::park_aps();
        log::info!("smp", "nosmp requested; {parked} secondary processor(s) parked in halt (single-CPU diagnostic mode)");
        0
    } else {
        arch::smp::start_aps()
    };
    if aps > 0 {
        let acknowledged = arch::smp::self_test();
        log::info!("smp", "AP startup gate: {} secondary CPU(s) online, {} IPI acknowledgement(s)", aps, acknowledged);
        sysinfo::record_selftest("smp", &format!("{} APs online, {} IPI acks", aps, acknowledged));
    }
    // The PIC masks every line when it is initialised and the local APIC is
    // needed for message-signalled interrupts, so the disk's completion
    // interrupt can only be set up now, not when the disk was mounted above.
    drivers::virtio_blk::enable_interrupt();

    let Some(fb) = boot.framebuffer else {
        log::error!("display", "the bootloader provided no framebuffer; nothing to draw on");
        arch::enable_interrupts();
        loop {
            arch::wait_for_interrupt();
        }
    };
    // SAFETY: `fb` is the bootloader's framebuffer, mapped by `memory::paging`;
    // the display is the only code that draws to it.
    let mut display = match unsafe { Display::new(&fb) } {
        Ok(d) => d,
        Err(e) => panic!("unusable framebuffer: {e}"),
    };
    panic_screen::install(fb);
    log::info!("display", "{}x{} {} bpp framebuffer, write-combined", fb.width, fb.height, fb.bits_per_pixel);
    {
        use stoat_gfx::Point;
        use ui::theme::{Fonts, Theme, chrome};

        let size = display.size();
        let bounds = Rect::new(0, 0, size.w, size.h);
        let mut canvas = display.canvas();
        canvas.clear(chrome::BOOT_GROUND);
        let mark = Rect::new((size.w - 56) / 2, (size.h - 100) / 2, 56, 56);
        ui::icons::draw_logo(&mut canvas, mark, &Theme::default());
        let name = "StoatOS";
        let name_width = Fonts::HEADING.text_width(name);
        canvas.draw_text(Fonts::HEADING, Point::new((size.w - name_width) / 2, mark.bottom() + 12), name, chrome::BOOT_INK);
        display.present(&[bounds]);
    }

    #[cfg(not(feature = "usb-input-test"))]
    let ps2 = drivers::ps2::init(fb.width as i32, fb.height as i32);
    #[cfg(feature = "usb-input-test")]
    let ps2 = {
        log::warn!("input", "PS/2 input disabled for the isolated USB HID acceptance build");
        drivers::ps2::Ps2Status { keyboard: false, mouse: false, mouse_wheel: false }
    };
    drivers::xhci::set_screen_bounds(fb.width as i32, fb.height as i32);
    if !ps2.keyboard {
        log::warn!("input", "no working PS/2 keyboard");
    }
    if !ps2.mouse {
        log::warn!("input", "no working PS/2 mouse");
    }

    arch::enable_interrupts();
    let (t0, cycles0) = (time::ticks(), time::tsc_now());
    time::sleep_ms(50);
    let elapsed = time::ticks() - t0;
    // The tick clock may legitimately run slow: an idle virtual CPU on a coarse
    // host timer delivers a fraction of the 1 kHz interrupts, and the kernel
    // then recovers the lost time from the TSC. What must hold is that the
    // timer is alive at all.
    assert!(elapsed >= 1, "timer interrupts are not arriving ({elapsed} ticks in 50 ms)");
    let real_ms = time::tsc_micros_since(cycles0) / 1000;
    if real_ms >= 40 && elapsed * 2 < real_ms {
        log::warn!(
            "selftest",
            "timer: ok, but only {elapsed} of ~{real_ms} due ticks arrived (host timer coalescing); uptime is corrected from the TSC"
        );
    } else {
        log::info!("selftest", "timer: ok ({elapsed} ticks in ~{real_ms} ms)");
    }
    drivers::virtio_blk::verify_interrupt();

    // Everything needed from the bootloader has been copied: give its memory
    // back. At 128 MiB this is roughly a third of the machine.
    let reclaimed = memory::reclaim_bootloader_memory(boot);
    log::info!("memory", "reclaimed {} KiB of bootloader memory", reclaimed / 1024);

    let settings = fs::with(|vfs| vfs.read_to_string(desktop::settings::CONFIG_PATH))
        .map(|text| desktop::settings::Settings::from_config_text(&text))
        .unwrap_or_default();
    let mut desktop = desktop::Desktop::new(display.size(), settings);
    // The NIC must be up before the first user process: a startup application
    // may need the network immediately, and DHCP runs from the desktop loop.
    net::init();
    process::init();
    process::kernel_thread_selftest();
    let recovered = fs::with(stoat_pkg::recover);
    if recovered != 0 {
        log::info!("installer", "cleaned up {recovered} interrupted installation file set(s)");
    }
    // Signed application packages the data volume carries (the optional desktop
    // set the boot image omits) and a Security installation's tools are installed
    // here, through the same authenticated StoatPKG path `install` uses, before
    // any user program runs.
    provision::first_boot();
    desktop.open_app(apps::AppKind::Terminal, None, time::uptime_ms());

    log::info!("kernel", "boot complete");
    run_desktop(&mut display, &mut desktop)
}

#[cfg(feature = "bench")]
fn bench_us_since(started: u64) -> u64 {
    time::tsc_now().saturating_sub(started) / time::tsc_per_us().max(1)
}

/// The kernel event loop: input → update → repaint → sleep.
///
/// This runs as scheduler task 0 and is preemptible by userspace processes.
/// Trusted desktop app callbacks still share this task and must return promptly.
fn run_desktop(display: &mut Display, desktop: &mut desktop::Desktop) -> ! {
    let mut last_second = u64::MAX;
    let mut wall_clock = None;
    let mut first_frame = true;
    // Reused recomposition-region buffer: a presented frame must not allocate
    // for scratch space. Capacity is the damage region's own upper bound.
    let mut regions_scratch: Vec<Rect> = Vec::with_capacity(MAX_REGION_RECTS);
    // Composition cost since the last report: frames, microseconds, pixels.
    let (mut stat_frames, mut stat_us, mut stat_max_us, mut stat_px, mut stat_since) = (0u64, 0u64, 0u64, 0u64, time::uptime_ms());
    // The cache-check image keeps one full-screen reference surface. It is
    // allocated once and reused; a production build does not contain this path.
    #[cfg(feature = "glass-cache-check")]
    let mut glass_reference = {
        let size = display.size();
        match stoat_gfx::canvas::Surface::try_new(size.w, size.h) {
            Ok(surface) => {
                log::info!("glass-check", "same-frame reference enabled: {}x{}", size.w, size.h);
                Some(surface)
            }
            Err(_) => {
                log::error!("glass-check", "cannot allocate the {}x{} reference surface; cache check disabled", size.w, size.h);
                None
            }
        }
    };
    // The frame split, at its worst in the same window: a slow frame that is
    // all paint and a slow frame that is all copy need different fixes.
    let (mut stat_paint_max_us, mut stat_present_max_us) = (0u64, 0u64);
    loop {
        // Benchmark builds time the part of the iteration that runs before the
        // shell halts, so idle CPU can be reported next to the frame numbers.
        #[cfg(feature = "bench")]
        let iteration_started = time::tsc_now();
        #[cfg(feature = "bench")]
        {
            bench::note_loop();
        }
        // Console and log output produced by a system call is queued instead of
        // waited out with interrupts disabled; this is where it goes to the
        // wire, while the desktop can still be preempted between chunks.
        #[cfg(feature = "bench")]
        let log_started = time::tsc_now();
        log::drain(log::FLUSH_CHUNK * 4);
        #[cfg(feature = "bench")]
        bench::note_log(bench_us_since(log_started));
        #[cfg(feature = "bench")]
        let poll_started = time::tsc_now();
        drivers::xhci::poll();
        #[cfg(feature = "bench")]
        bench::note_poll(bench_us_since(poll_started));
        #[cfg(feature = "bench")]
        let house_started = time::tsc_now();
        process::desktop_idle(false);
        process::housekeeping();
        #[cfg(feature = "bench")]
        bench::note_housekeeping(bench_us_since(house_started));
        let now_ms = time::uptime_ms();
        #[cfg(feature = "bench")]
        bench::sample(now_ms);
        while let Some(event) = input::pop() {
            desktop.handle_input(event, time::uptime_ms());
        }

        let uptime_secs = now_ms / 1000;
        if uptime_secs != last_second {
            last_second = uptime_secs;
            wall_clock = time::wall_clock();
        }
        #[cfg(feature = "bench")]
        let update_started = time::tsc_now();
        desktop.update(now_ms, uptime_secs, wall_clock);
        #[cfg(feature = "bench")]
        bench::note_update(bench_us_since(update_started));

        if let Some(action) = desktop.take_action() {
            desktop.flush_settings();
            match action {
                SystemAction::Shutdown => power::shutdown(),
                SystemAction::Reboot => power::reboot(),
            }
        }

        #[cfg(feature = "bench")]
        let allocations_before = memory::heap::allocations();
        let (damage, damage_len) = desktop.take_damage();
        let damage = &damage[..damage_len];
        #[cfg(feature = "glass-cache-check")]
        let presentations = desktop.presentations();
        if !damage.is_empty() {
            let frame_start = time::uptime_ms();
            // Microsecond resolution for the frame-time distribution: whole
            // milliseconds cannot tell a 0 ms frame from a 0.9 ms one.
            let frame_started = time::tsc_now();
            let switches_before = process::context_switches();
            let damage_px = damage.iter().map(|r| r.area() as u64).sum::<u64>();
            latency::note_damage(damage.len() as u64, damage_px, damage.iter().fold(Rect::default(), |acc, r| acc.union(r)).area() as u64);
            {
                desktop.paint_regions(damage, &mut regions_scratch);
                let mut canvas = display.canvas();
                #[cfg(feature = "bench")]
                let painted_regions = regions_scratch.len() as u64;
                for region in regions_scratch.iter().copied() {
                    desktop.paint_region(&mut canvas, region);
                }
                // Benchmark builds bracket the whole present path (damage,
                // region planning and paint) so the report counts every heap
                // allocation one presented frame made.
                #[cfg(feature = "bench")]
                bench::note_frame_paint(memory::heap::allocations().saturating_sub(allocations_before), painted_regions);
            }
            #[cfg(feature = "glass-cache-check")]
            if let Some(reference) = glass_reference.as_mut() {
                let size = display.size();
                let screen = Rect::new(0, 0, size.w, size.h);
                let mut source = display.canvas();
                let copied = source.copy_out_rect(screen, reference, stoat_gfx::geom::Point::new(0, 0));
                drop(source);
                if copied && !desktop.is_animating() && desktop.presentations() == presentations {
                    // One reference pass over the union of the presented
                    // rectangles: painting each separately could overlap, and
                    // the last paint of an overlap would see a different clip
                    // from the single merged region production uses.
                    let presented = damage.iter().fold(Rect::new(0, 0, 0, 0), |acc, rect| acc.union(rect));
                    if presented.right() >= size.w - 2 {
                        crate::log::info!("glass-check", "edge frame damage={:?} regions={:?}", damage, &regions_scratch[..]);
                    }
                    desktop.paint_reference(&mut reference.canvas(), presented);
                    if desktop.presentations() == presentations {
                        glass_check::compare(display.pixels(), reference.pixels(), size.w, size.h, &damage);
                    } else {
                        crate::log::info!("glass-check", "skipped comparison: a client presented during reference paint");
                    }
                }
            }
            let painted = time::tsc_now();
            display.present(&damage);
            let presented = time::tsc_now();
            // The pointer-to-pixels half of the drag measurement: the frame
            // that carried a grabbed move is now in the framebuffer.
            latency::note_drag_presented();
            display::record_frame(time::uptime_ms() - frame_start, damage.iter().map(|r| r.area() as u64).sum());
            let per_us = time::tsc_per_us().max(1);
            let paint_us = painted.saturating_sub(frame_started) / per_us;
            let present_us = presented.saturating_sub(painted) / per_us;
            let frame_us = presented.saturating_sub(frame_started) / per_us;
            let preempted = process::context_switches() != switches_before;
            latency::note_frame(frame_us, paint_us, present_us, preempted);
            #[cfg(feature = "bench")]
            {
                bench::note_frame(frame_us, paint_us, present_us, preempted);
                let screen_px = display.size().w as u64 * display.size().h as u64;
                let full_screen = screen_px != 0 && damage_px * 2 >= screen_px;
                bench::note_frame_damage(damage_px, full_screen, preempted);
            }
            stat_paint_max_us = stat_paint_max_us.max(paint_us);
            stat_present_max_us = stat_present_max_us.max(present_us);
            stat_frames += 1;
            stat_us += frame_us;
            stat_max_us = stat_max_us.max(frame_us);
            stat_px += damage.iter().map(|r| r.area() as u64).sum::<u64>();
            if time::uptime_ms().saturating_sub(stat_since) >= 1000 {
                log::info!(
                    "desktop",
                    "compose: {stat_frames} frame(s), mean {} us, max {stat_max_us} us, paint max {stat_paint_max_us} us, present max {stat_present_max_us} us, {} px/frame, glass grid {} KiB, {}",
                    stat_us / stat_frames,
                    stat_px / stat_frames,
                    ui::glass::scratch_bytes() / 1024,
                    ui::glass::tier().name()
                );
                let (backdrop, windows, chrome) = latency::paint_means();
                let (shadow, glass, content, light) = latency::window_paint_means();
                let (occlusion, extra) = latency::wm_paint_means();
                let (dock, ghosts, snap, scan, setup) = latency::wm_split_means();
                let (rects, split) = (latency::paint_rects(), latency::wm_extra_counts());
                let (animated, maximized) = latency::window_paths();
                let (damage_rects, damage_px, damage_bound) = latency::damage_means();
                let (reuses, reused_px) = latency::glass_reuse();
                if reuses != 0 || stat_frames != 0 {
                    log::info!(
                        "desktop",
                        "glass cache: {reuses} piece(s) reused, {reused_px} px since boot, {} rebuilt",
                        latency::glass_rebuilds()
                    );
                }
                let (calls, grid, lens, write, total) = stoat_gfx::liquid::liquid_stages();
                let surfaces = calls.max(1);
                let per_us = time::tsc_per_us().max(1);
                log::info!(
                    "desktop",
                    "liquid: {surfaces} surface(s), per surface grid {} us, lens {} us, write {} us, all {} us",
                    grid / surfaces / per_us,
                    lens / surfaces / per_us,
                    write / surfaces / per_us,
                    total / surfaces / per_us
                );
                log::info!(
                    "desktop",
                    "paint: backdrop {backdrop} us, windows {windows} us (shadow {shadow}, glass {glass}, content {content}, light {light}, occlusion {occlusion}, extra {extra}, scan {scan}, setup {setup}), chrome {chrome} us per frame, paths animated {animated} maximized {maximized}, rects {rects} per frame, overlays dock {dock} us ghosts {ghosts} us snap {snap} us (calls {}/{}/{}, px {}/{}/{}), damage {damage_rects} rect(s) {damage_px} px in {damage_bound} px",
                    split[0].0,
                    split[1].0,
                    split[2].0,
                    split[0].1,
                    split[1].1,
                    split[2].1
                );
                let (panel_us, dock_shadow, dock_glass, dock_items, dock_light) = (
                    latency::paint_share(latency::PAINT_CHROME_PANEL),
                    latency::paint_share(latency::PAINT_CHROME_DOCK_SHADOW),
                    latency::paint_share(latency::PAINT_CHROME_DOCK_GLASS),
                    latency::paint_share(latency::PAINT_CHROME_DOCK_ITEMS),
                    latency::paint_share(latency::PAINT_CHROME_DOCK_LIGHT),
                );
                let (overlays_us, drag_us, cursor_us) = (
                    latency::paint_share(latency::PAINT_CHROME_OVERLAYS),
                    latency::paint_share(latency::PAINT_CHROME_DRAG),
                    latency::paint_share(latency::PAINT_CHROME_CURSOR),
                );
                log::info!(
                    "desktop",
                    "chrome: panel {panel_us} us, dock {dock_shadow}+{dock_glass}+{dock_items}+{dock_light} us (shadow/glass/items/light), overlays {overlays_us} us, drag {drag_us} us, cursor {cursor_us} us per frame"
                );
                let drag = latency::drag_latency();
                if drag.pointer_events != 0 || drag.moves != 0 {
                    log::info!(
                        "desktop",
                        "input: {} pointer event(s), {} grabbed move(s), {} frame(s) presented carrying one, pointer->geometry p50 {} us pointer->geometry p95 {} us pointer->geometry max {} us, geometry->present p50 {} us geometry->present p95 {} us geometry->present max {} us",
                        drag.pointer_events,
                        drag.moves,
                        drag.presented,
                        drag.to_geometry.0,
                        drag.to_geometry.1,
                        drag.to_geometry.2,
                        drag.to_present.0,
                        drag.to_present.1,
                        drag.to_present.2
                    );
                }
                latency::reset_paint();
                stoat_gfx::liquid::reset_stages();
                let wire = log::stats();
                // A record the wire could not take is a hole in every log-based
                // test; report it next to the frame it disturbed.
                log::info!(
                    "desktop",
                    "log: {} byte(s) queued, {} record(s) dropped, {} byte(s) lost, wire {} us max",
                    wire.pending,
                    wire.wire_drops,
                    wire.wire_lost,
                    wire.max_wire_us
                );
                (stat_frames, stat_us, stat_max_us, stat_px, stat_since) = (0, 0, 0, 0, time::uptime_ms());
                stat_paint_max_us = 0;
                stat_present_max_us = 0;
            }
            if first_frame {
                first_frame = false;
                log::info!("desktop", "first frame presented; desktop ready");
                faults::trigger();
            }
        }

        #[cfg(feature = "bench")]
        bench::note_cpu(iteration_started);
        // Sleep until the next interrupt, but only if nothing arrived while we
        // were working: checking with interrupts masked and then executing
        // `sti; hlt` back to back cannot lose a wake-up.
        let frame_deadline = desktop.frame_deadline_ms();
        arch::disable_interrupts();
        if input::has_pending() || desktop.has_damage() || frame_deadline.is_some() {
            arch::enable_interrupts();
            if let Some(due) = frame_deadline {
                // A halted vCPU only wakes on the host timer. QEMU on Windows
                // coalesces the guest's 1 kHz PIT to about one host timer
                // period (~15.6 ms), which misses a 10 ms animation frame.
                // Stay awake to the deadline only while a page animates; an
                // idle desktop still halts and sleeps.
                let now = time::uptime_ms();
                let until = due.min(now.saturating_add(12));
                while time::uptime_ms() < until {
                    core::hint::spin_loop();
                }
            }
        } else {
            process::desktop_idle(true);
            arch::wait_for_interrupt();
        }
    }
}
