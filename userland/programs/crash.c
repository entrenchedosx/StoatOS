/* Dies in a chosen way. The kernel must contain the fault, report the status
 * 128 plus the CPU exception vector, and keep running everything else. */
// tiger-stack: 64
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>

static volatile int sink;

/* Unbounded recursion is the point of this function: it must overflow the stack. */
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Winfinite-recursion"
static int recurse(int depth)
{
    volatile char frame[512];
    frame[0] = (char)depth;
    return recurse(depth + 1) + frame[0];
}
#pragma clang diagnostic pop

int main(int argc, char **argv)
{
    const char *how = argc > 1 ? argv[1] : "null";
    fflush(stdout);
    if (strcmp(how, "null") == 0) {
        *(volatile int *)0 = 1;
    } else if (strcmp(how, "kernel") == 0) {
        sink = *(volatile int *)0xffff800000000000UL;
    } else if (strcmp(how, "div") == 0) {
        /* Written in assembly: the compiler is entitled to assume that a C
         * division never has a zero divisor and may fold it away. */
        __asm__ volatile("xorl %%edx, %%edx\n\tmovl $1, %%eax\n\tdivl %0" : : "r"(0u) : "eax", "edx", "cc");
    } else if (strcmp(how, "ud") == 0) {
        __builtin_trap();
    } else if (strcmp(how, "text") == 0) {
        *(volatile char *)main = 0;
    } else if (strcmp(how, "stack") == 0) {
        sink = recurse(0);
    } else if (strcmp(how, "abort") == 0) {
        abort();
    } else if (strcmp(how, "privileged") == 0) {
        __asm__ volatile("hlt");
    } else if (strcmp(how, "guard") == 0) {
        /* A guard page: reading PROT_NONE memory faults. */
        char *p = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        mprotect(p + 4096, 4096, PROT_NONE);
        p[0] = 1; /* the first page is fine */
        sink = *(volatile char *)(p + 4096);
    } else if (strcmp(how, "readonly") == 0) {
        char *p = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        mprotect(p, 4096, PROT_READ);
        *(volatile char *)p = 1;
    } else if (strcmp(how, "nx") == 0) {
        /* Data memory is not executable: jumping into a read/write page faults. */
        unsigned char *p = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        p[0] = 0xC3;
        ((void (*)(void))p)();
    } else if (strcmp(how, "unmapped") == 0) {
        char *p = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        munmap(p, 4096);
        sink = *(volatile char *)p;
    }
    return 0; /* an unknown mode simply exits cleanly */
}
