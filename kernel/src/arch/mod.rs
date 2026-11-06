//! Architecture support. TigerOS targets x86-64 only; everything that touches
//! CPU instructions, descriptor tables or legacy PC hardware lives here so the
//! rest of the kernel stays architecture-neutral.

pub mod apic;
pub mod cpu;
pub mod entry;
pub mod gdt;
pub mod idt;
pub mod interrupts;
pub mod pic;
pub mod pit;
pub mod rtc;
pub mod serial;
pub mod stack;

use x86_64::instructions::interrupts as irq;

/// Whether maskable interrupts are currently enabled on this CPU.
#[inline]
pub fn interrupts_enabled() -> bool {
    irq::are_enabled()
}

/// Masks maskable interrupts on this CPU.
#[inline]
pub fn disable_interrupts() {
    irq::disable();
}

/// Unmasks maskable interrupts on this CPU.
#[inline]
pub fn enable_interrupts() {
    irq::enable();
}

/// Atomically enables interrupts and halts until the next one arrives.
///
/// `sti; hlt` is executed back to back: the CPU delivers a pending interrupt
/// only after the instruction following `sti`, so no wake-up can be lost between
/// checking for work and sleeping.
#[inline]
pub fn wait_for_interrupt() {
    irq::enable_and_hlt();
}

/// Stops the CPU permanently with interrupts disabled.
pub fn halt_forever() -> ! {
    loop {
        irq::disable();
        x86_64::instructions::hlt();
    }
}

/// Runs `f` with interrupts masked and restores the previous state afterwards.
#[inline]
pub fn without_interrupts<R>(f: impl FnOnce() -> R) -> R {
    irq::without_interrupts(f)
}
