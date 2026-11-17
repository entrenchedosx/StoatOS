//! Restart and power-off.

use x86_64::instructions::port::Port;

use crate::{acpi, arch};

/// PM1 control register bit that triggers the sleep state.
const SLP_EN: u16 = 1 << 13;
const SLP_TYP_SHIFT: u16 = 10;

/// Restarts the machine.
///
/// First asks the keyboard controller to pulse the CPU reset line (the
/// traditional PC method); if the machine is still running afterwards it forces
/// a triple fault by loading an empty IDT and raising an exception.
pub fn reboot() -> ! {
    if let Err(error) = crate::fs::with(|vfs| vfs.sync()) {
        crate::log::error!("power", "filesystem sync before reboot failed: {error}");
    }
    arch::disable_interrupts();
    crate::log::info!("power", "restarting");
    // The log is queued for the wire now; a reset would end the boot before the
    // record reached the serial port, and a test reads its evidence from there.
    crate::log::flush();
    // SAFETY: 0xFE on the 8042 command port pulses the reset line; this is the
    // documented way to restart a PC and has no other side effects.
    unsafe { Port::<u8>::new(0x64).write(0xFE) };
    for _ in 0..1_000_000 {
        core::hint::spin_loop();
    }
    crate::log::warn!("power", "keyboard-controller reset ignored; forcing a triple fault");
    let empty = x86_64::structures::DescriptorTablePointer { limit: 0, base: x86_64::VirtAddr::zero() };
    // SAFETY: deliberately breaks the machine: with no IDT the breakpoint
    // cannot be delivered, escalating to a triple fault, i.e. a CPU reset.
    unsafe {
        x86_64::instructions::tables::lidt(&empty);
        core::arch::asm!("int3");
    }
    arch::halt_forever()
}

/// Powers the machine off via ACPI (S5). If that is impossible, halts and says
/// it is safe to switch the machine off.
pub fn shutdown() -> ! {
    if let Err(error) = crate::fs::with(|vfs| vfs.sync()) {
        crate::log::error!("power", "filesystem sync before shutdown failed: {error}");
    }
    arch::disable_interrupts();
    let log = crate::log::stats();
    crate::log::info!(
        "power",
        "log: {} records, {} bytes, {} dropped, {} truncated, {} pending; max holds ring {} us, wire {} us",
        log.records,
        log.bytes,
        log.dropped,
        log.truncated,
        log.pending,
        log.max_ring_us,
        log.max_wire_us
    );
    crate::log::info!("power", "powering off");
    // Powering off ends the log: finish the queue before the machine stops.
    crate::log::flush();
    match acpi::power_off_info() {
        Some(info) => {
            crate::log::info!(
                "power",
                "ACPI S5: PM1a_CNT port {:#x}, SLP_TYPa {}, SLP_TYPb {}",
                info.pm1a_control,
                info.slp_typ_a,
                info.slp_typ_b
            );
            // SAFETY: writes the sleep-type/enable value to the PM1 control
            // registers the firmware described; this powers the system off.
            unsafe {
                Port::<u16>::new(info.pm1a_control).write(info.slp_typ_a << SLP_TYP_SHIFT | SLP_EN);
                if let Some(port) = info.pm1b_control {
                    Port::<u16>::new(port).write(info.slp_typ_b << SLP_TYP_SHIFT | SLP_EN);
                }
            }
            // Give the platform a moment to act.
            for _ in 0..50_000_000u32 {
                core::hint::spin_loop();
            }
            crate::log::error!("power", "ACPI power-off did not take effect");
        }
        None => crate::log::error!("power", "ACPI power-off information unavailable"),
    }
    crate::log::emergency(format_args!("It is now safe to turn off your machine.\n"));
    arch::halt_forever()
}
