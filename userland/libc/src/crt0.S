# StoatOS process entry. The kernel enters here with the stack pointer at the
# System V initial stack: argc, then the argv pointers, a null, the envp
# pointers, a null and the auxiliary vector (docs/ABI.md). The stack pointer is
# 16-byte aligned at entry; it is re-aligned anyway so that a corrupted start
# state cannot misalign the first call.
    .text
    .globl _start
    .type _start, @function
_start:
    xorl %ebp, %ebp
    movq %rsp, %rdi
    andq $-16, %rsp
    call __stoat_start
    ud2
    .size _start, . - _start
