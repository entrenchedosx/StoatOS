//! TigerOS kernel.
//!
//! A small, modular monolithic x86-64 kernel written in Rust. It is booted by
//! Limine, owns its page tables and heap, drives PS/2 input and the boot
//! framebuffer directly, and hosts the Tiger Desktop and its applications as
//! kernel-resident components (there is no ring-3 userspace yet).

#![no_std]
#![no_main]

extern crate alloc;

mod arch;
mod boot;
mod fatal;
mod log;
mod memory;
mod panic;
mod sync;
mod time;

/// TigerOS version string.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Kernel entry, called from `_start` on the boot stack with interrupts disabled.
pub extern "C" fn kernel_main() -> ! {
    arch::serial::init();
    log::info!("kernel", "TigerOS {} starting (git {} {})", VERSION, env!("TIGEROS_GIT_COMMIT"), env!("TIGEROS_GIT_DIRTY"));

    let boot = boot::init();
    memory::set_hhdm_offset(boot.hhdm_offset);
    log::info!(
        "boot",
        "{} {} via {}, Limine base revision {}, HHDM {:#x}",
        boot.bootloader_name,
        boot.bootloader_version,
        boot.firmware.name(),
        boot.base_revision,
        boot.hhdm_offset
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
    memory::selftest::run();

    arch::pic::init();
    time::init();
    let apic = arch::apic::init_virtual_wire();
    log::info!("apic", "local APIC {:?}, id {}, version {:#x}", apic.mode, apic.id, apic.version);

    arch::enable_interrupts();
    let t0 = time::ticks();
    time::sleep_ms(50);
    let elapsed = time::ticks() - t0;
    assert!(elapsed >= 40, "timer interrupts are not arriving ({elapsed} ticks in 50 ms)");
    log::info!("selftest", "timer: ok ({elapsed} ticks in 50 ms)");

    log::info!("kernel", "boot complete");
    loop {
        arch::wait_for_interrupt();
    }
}
