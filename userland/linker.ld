/*
 * Linker script for statically linked TigerOS C programs.
 *
 * It follows the contract of the kernel's ELF loader (docs/ABI.md): ET_EXEC at
 * 0x400000, every LOAD segment page aligned with a congruent file offset, no
 * segment both writable and executable, an optional initial-exec TLS template,
 * and no dynamic sections. Program headers are left to the linker so that
 * `-z stack-size=N` reaches PT_GNU_STACK, which the loader reads as the main
 * stack size.
 */
OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)
SECTIONS {
    . = 0x400000;
    .text : ALIGN(4096) { *(.text .text.*) . = ALIGN(4096); }
    .rodata : ALIGN(4096) { *(.rodata .rodata.*) . = ALIGN(4096); }
    .tdata : ALIGN(64) { *(.tdata .tdata.*) }
    .tbss : ALIGN(64) { *(.tbss .tbss.*) }
    .data : ALIGN(4096) { *(.data .data.*) *(.got .got.*) }
    /* Constructors and destructors of static objects (C++, and attribute constructor). */
    .init_array : ALIGN(8) { __init_array_start = .; KEEP(*(SORT_BY_INIT_PRIORITY(.init_array.*) .init_array .ctors)); __init_array_end = .; }
    .fini_array : ALIGN(8) { __fini_array_start = .; KEEP(*(.fini_array .fini_array.* .dtors)); __fini_array_end = .; }
    .bss : ALIGN(4096) { *(.bss .bss.*) *(COMMON) . = ALIGN(4096); }
    /DISCARD/ : { *(.eh_frame*) *(.note .note.*) *(.comment*) *(.rela.*) }
}
