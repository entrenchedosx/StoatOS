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
    /* The thread-local template starts a writable LOAD segment of its own, and
     * the loader requires every LOAD segment to be page aligned. */
    .tdata : ALIGN(4096) { *(.tdata .tdata.*) }
    .tbss : ALIGN(64) { *(.tbss .tbss.*) }
    /* Full RELRO: lld places these output sections in PT_GNU_RELRO, and the
     * kernel makes the segment read-only after applying relocations. Each
     * ends on a page boundary so protecting it cannot take neighbouring
     * writable data with it. */
    .data.rel.ro : ALIGN(4096) { *(.data.rel.ro .data.rel.ro.*) . = ALIGN(4096); }
    /* Constructors and destructors of static objects (C++, and attribute constructor). */
    .init_array : ALIGN(8) { __init_array_start = .; KEEP(*(SORT_BY_INIT_PRIORITY(.init_array.*) .init_array .ctors)); __init_array_end = .; }
    .fini_array : ALIGN(8) { __fini_array_start = .; KEEP(*(.fini_array .fini_array.* .dtors)); __fini_array_end = .; }
    .got : ALIGN(4096) { *(.got .got.*) *(.got.plt .got.plt.*) . = ALIGN(4096); }
    .data : ALIGN(4096) { *(.data .data.*) }
    .bss : ALIGN(4096) { *(.bss .bss.*) *(COMMON) . = ALIGN(4096); }
    /DISCARD/ : { *(.eh_frame*) *(.note .note.*) *(.comment*) *(.rela.*) }
}
