# TigerOS ELF interpreter entry. The kernel enters here with the System V
# initial stack (argc, argv, envp, auxv) and 16-byte alignment. The interpreter
# is a static ET_EXEC: its own C library is already initialised by the kernel's
# TLS setup, so this only saves the stack pointer and calls main.
    .text
    .globl _start
    .type _start, @function
_start:
    xorl %ebp, %ebp
    movq %rsp, __tiger_interp_initial_sp(%rip)
    xorl %edi, %edi
    xorl %esi, %esi
    xorl %edx, %edx
    andq $-16, %rsp
    call main
    ud2
    .size _start, . - _start

# void __tiger_interp_enter(void *entry, void *sp)
# Transfers control to the executable with its original stack: the interpreter
# has finished its work and must leave no frame behind.
    .globl __tiger_interp_enter
    .type __tiger_interp_enter, @function
__tiger_interp_enter:
    movq %rdi, %rax
    movq %rsi, %rsp
    xorl %ebp, %ebp
    jmp *%rax
    ud2
    .size __tiger_interp_enter, . - __tiger_interp_enter
