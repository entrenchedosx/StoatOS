OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)
PHDRS {
    text PT_LOAD FLAGS(5);
    rodata PT_LOAD FLAGS(4);
    tls PT_TLS FLAGS(6);
    data PT_LOAD FLAGS(6);
    /* The kernel makes this range read-only after relocations. It overlaps the
       writable LOAD on purpose: PT_GNU_RELRO is a protection window, not a
       fourth mapping. */
    relro PT_GNU_RELRO FLAGS(4);
    /* PT_GNU_STACK carries the initial stack size the kernel maps. lld sets
       p_memsz from the `.stack` section below, not from `-z stack-size=`, when
       a script defines this header explicitly. `__stack_size` is supplied per
       binary by build.rs (`--defsym`); its default is zero, which keeps the
       loader's 64 KiB for programs that do not ask for more. */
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
    /* Full RELRO for Rust images too: the kernel protects PT_GNU_RELRO after
       the image is mapped. Page-align both ends so the protected range cannot
       include neighbouring writable data. */
    .data.rel.ro : ALIGN(4096) { *(.data.rel.ro .data.rel.ro.*) . = ALIGN(4096); } :data :relro
    .got : ALIGN(4096) { *(.got .got.*) *(.got.plt .got.plt.*) . = ALIGN(4096); } :data :relro
    .data : ALIGN(4096) { *(.data .data.*) } :data
    .bss : ALIGN(4096) { *(.bss .bss.*) . = ALIGN(4096); } :data
    /* A NOBITS section assigned to PT_GNU_STACK. It occupies no file bytes and
       is never loaded as part of the image; it exists solely to give the
       program header its p_memsz. */
    .stack (NOLOAD) : ALIGN(4096) { . += DEFINED(__stack_size) ? __stack_size : 0; } :stack
    /* EH frames are discarded for Rust userspace images: they do not unwind
       through these frames. This is scoped to the Rust image script; native C
       and C++ programs are linked by `xtask cbuild` with libunwind and keep
       their .eh_frame/.gcc_except_table (docs/RUNTIME_PHASE2B.md). LSDA tables
       are preserved above so this policy is about frames only, never about
       exception metadata that a linked unwinder would need. */
    /DISCARD/ : { *(.eh_frame*) *(.note .note.*) *(.comment*) }
}
