OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)
PHDRS {
    text PT_LOAD FLAGS(5);
    rodata PT_LOAD FLAGS(4);
    data PT_LOAD FLAGS(6);
}
SECTIONS {
    . = 0x400000;
    .text : ALIGN(4096) { *(.text .text.*) . = ALIGN(4096); } :text
    .rodata : ALIGN(4096) { *(.rodata .rodata.*) . = ALIGN(4096); } :rodata
    .data : ALIGN(4096) { *(.data .data.*) *(.got .got.*) } :data
    .bss : ALIGN(4096) { *(.bss .bss.*) *(COMMON) . = ALIGN(4096); } :data
    /DISCARD/ : { *(.eh_frame*) *(.note .note.*) *(.comment*) }
}
