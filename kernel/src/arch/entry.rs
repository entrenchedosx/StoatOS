//! Kernel entry point.
//!
//! Limine jumps to `_start` in 64-bit long mode on its own (small) stack with
//! interrupts disabled. The first thing the kernel does is switch to a stack it
//! owns that has a guard page below it, then call [`crate::kernel_main`].

use core::arch::global_asm;

use super::stack::KernelStack;

/// Size of the boot/main kernel stack in bytes.
pub const BOOT_STACK_SIZE: usize = 512 * 1024;

#[unsafe(link_section = ".bss.boot_stack")]
static BOOT_STACK: KernelStack<BOOT_STACK_SIZE> = KernelStack::new();

/// The boot stack, used for the lifetime of the kernel's main context.
pub fn boot_stack() -> &'static KernelStack<BOOT_STACK_SIZE> {
    &BOOT_STACK
}

global_asm!(
    r#"
    .section .text._start, "ax", @progbits
    .global _start
    .type _start, @function
_start:
    cli
    cld
    lea rsp, [rip + {stack} + {total}]
    xor ebp, ebp
    call {main}
    ud2
    .size _start, . - _start
    "#,
    stack = sym BOOT_STACK,
    total = const KernelStack::<BOOT_STACK_SIZE>::TOTAL,
    main = sym crate::kernel_main,
);
