/*
 * debugtarget: a small multi-function program used by the StoatOS debugging
 * acceptance test. It exits normally (status 0) unless its first argument is
 * "crash", in which case it deliberately dereferences a null pointer so the
 * kernel has a real #PF to report to the tracer.
 */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

int debug_add(int a, int b)
{
    return a + b;
}

int debug_crash(int *pointer)
{
    return *pointer;
}

int main(int argc, char **argv)
{
    int sum = debug_add(20, 22);
    printf("debugtarget: sum=%d\n", sum);
    fflush(stdout);
    if (argc > 1) {
        /* The address comes from an argument so the compiler cannot prove it
         * is null and optimise the UB away; the caller passes "0". */
        uintptr_t address = (uintptr_t)strtoul(argv[1], NULL, 0);
        return debug_crash((int *)address);
    }
    return sum == 42 ? 0 : 1;
}
