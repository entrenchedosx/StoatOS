OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)
PHDRS {
    text PT_LOAD FLAGS(5);
    rodata PT_LOAD FLAGS(4);
    tls PT_TLS FLAGS(6);
    data PT_LOAD FLAGS(6);
}
SECTIONS {
    . = 0x400000;
    .text : ALIGN(4096) { *(.text .text.*) . = ALIGN(4096); } :text
    .rodata : ALIGN(4096) { *(.rodata .rodata.*) . = ALIGN(4096); } :rodata
    /* The kernel requires every LOAD segment to start on a page. .tdata begins
       the writable LOAD, and rodata only happens to end page-aligned for some
       images; align the segment itself so a larger rodata (the shaped Notes
       binary links the FreeType/HarfBuzz archives) cannot shift it. */
    .tdata : ALIGN(4096) { *(.tdata .tdata.*) } :data :tls
    .tbss : ALIGN(64) { *(.tbss .tbss.*) *(COMMON) . = ALIGN(64); } :data :tls
    .data : ALIGN(4096) { *(.data .data.*) *(.got .got.*) } :data
    .bss : ALIGN(4096) { *(.bss .bss.*) . = ALIGN(4096); } :data
    /* EH frames are discarded: TigerOS userspace does not unwind through
       Rust frames. The LSDA tables belong to those frames, and leaving them
       as orphans after .rodata pushed the writable LOAD off a page boundary
       in binaries that link C++ archives. */
    /DISCARD/ : { *(.eh_frame*) *(.gcc_except_table .gcc_except_table.*) *(.note .note.*) *(.comment*) }
}
