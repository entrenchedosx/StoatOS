/* TigerOS kernel linker script.
 *
 * Higher-half layout required by the Limine boot protocol: the image is linked
 * at 0xffffffff80000000 and split into three page-aligned PT_LOAD segments so the
 * kernel can enforce W^X when it builds its own page tables.
 */

OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)

PHDRS
{
    text    PT_LOAD FLAGS(5);   /* R + X */
    rodata  PT_LOAD FLAGS(4);   /* R     */
    data    PT_LOAD FLAGS(6);   /* R + W */
    dynamic PT_DYNAMIC FLAGS(6); /* relocation table for Limine KASLR */
}

SECTIONS
{
    . = 0xffffffff80000000;
    __kernel_start = .;

    .text : ALIGN(4096)
    {
        __text_start = .;
        *(.text .text.*)
        . = ALIGN(4096);
        __text_end = .;
    } :text

    .rodata : ALIGN(4096)
    {
        __rodata_start = .;
        *(.rodata .rodata.*)
        . = ALIGN(4096);
        __rodata_end = .;
    } :rodata

    .data : ALIGN(4096)
    {
        __data_start = .;
        /* Limine request section: start marker, requests, end marker (in that order). */
        KEEP(*(.limine_requests_start))
        KEEP(*(.limine_requests))
        KEEP(*(.limine_requests_end))
        *(.data .data.*)
        *(.got .got.*)
    } :data

    /* The dynamic table and its relative relocations are read by Limine
     * before handoff; they live in the writable image so the relocation
     * targets stay writable. Kept inside the data segment for W^X. */
    .dynamic : ALIGN(8)
    {
        *(.dynamic)
    } :data :dynamic

    .rela.dyn : ALIGN(8)
    {
        *(.rela.dyn)
        *(.rela.*)
    } :data

    .bss : ALIGN(4096)
    {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(4096);
        __data_end = .;
    } :data

    __kernel_end = .;

    /DISCARD/ :
    {
        *(.eh_frame*)
        *(.note .note.*)
        *(.comment*)
    }
}
