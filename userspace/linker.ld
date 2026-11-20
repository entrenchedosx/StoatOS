OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)
PHDRS {
    text PT_LOAD FLAGS(5);
    rodata PT_LOAD FLAGS(4);
    tls PT_TLS FLAGS(6);
    data PT_LOAD FLAGS(6);
    /* `-z stack-size=` only reaches the loader through a PT_GNU_STACK program
       header. With this script's explicit PHDRS lld emitted none, so the
       kernel silently used its default stack and a text-heavy app (or a
       FreeType recursion) ran out of it. Zero means "default" to the loader. */
    stack PT_GNU_STACK FLAGS(6);
}
SECTIONS {
    . = 0x400000;
    .text : ALIGN(4096) { *(.text .text.*) . = ALIGN(4096); } :text
    /* C++ LSDA tables belong with read-only data. They are kept, not discarded:
       ordinary Rust userspace does not unwind (the .eh_frame discard below is
       the long-standing policy for these images), but a future binary that
       links an unwinder must not silently lose its exception metadata. Keeping
       them here also stops them becoming orphans after .rodata, which used to
       push the writable LOAD segment off a page boundary. */
    .rodata : ALIGN(4096) { *(.rodata .rodata.*) *(.gcc_except_table .gcc_except_table.*) . = ALIGN(4096); } :rodata
    /* The kernel requires every LOAD segment to start on a page. .tdata begins
       the writable LOAD, and rodata only happens to end page-aligned for some
       images; align the segment itself so a larger rodata (the shaped Notes
       binary links the FreeType/HarfBuzz archives) cannot shift it. */
    .tdata : ALIGN(4096) { *(.tdata .tdata.*) } :data :tls
    .tbss : ALIGN(64) { *(.tbss .tbss.*) *(COMMON) . = ALIGN(64); } :data :tls
    .data : ALIGN(4096) { *(.data .data.*) *(.got .got.*) } :data
    .bss : ALIGN(4096) { *(.bss .bss.*) . = ALIGN(4096); } :data
    /* EH frames are discarded for Rust userspace images: they do not unwind
       through these frames. This is scoped to the Rust image script; native C
       and C++ programs are linked by `xtask cbuild` with libunwind and keep
       their .eh_frame/.gcc_except_table (docs/RUNTIME_PHASE2B.md). LSDA tables
       are preserved above so this policy is about frames only, never about
       exception metadata that a linked unwinder would need. */
    /DISCARD/ : { *(.eh_frame*) *(.note .note.*) *(.comment*) }
}
