# First instruction of a thread made by pthread_create. The kernel starts the
# thread here with rdi = the thread's control record (pthread.c) on its own
# 64 KiB stack. The first word of the record is the top of a stack the library
# allocated when the caller asked for more than 64 KiB, or zero.
    .text
    .globl __stoat_thread_entry
    .type __stoat_thread_entry, @function
__stoat_thread_entry:
    movq (%rdi), %rax
    testq %rax, %rax
    jz 1f
    movq %rax, %rsp
1:
    xorl %ebp, %ebp
    andq $-16, %rsp
    call __stoat_thread_main
    ud2
    .size __stoat_thread_entry, . - __stoat_thread_entry
