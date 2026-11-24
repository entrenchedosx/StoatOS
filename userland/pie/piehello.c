/*
 * The static PIE acceptance program: linked as ET_DYN with no interpreter, so
 * the kernel chooses its load bias and applies every R_X86_64_RELATIVE entry
 * before entry. The pointer table forces real relative relocations; the printed
 * address shows the bias a run received.
 */
#include <stdint.h>
#include <stdio.h>
#include <string.h>

/* Volatile elements force a real load from the relocated slots: a plain const
 * array lets the compiler branch directly to the string literals instead. */
static const char *volatile names[] = {"alpha", "beta"};
static int counter = 11;

int main(int argc, char **argv)
{
    counter += argc;
    /* The index depends on the run-time argument count, so the compiler cannot
     * fold `names[index]` to the address of the string literal. Both loads must
     * come from the relocated .data.rel.ro slots; a loader that ignores the
     * RELA addend makes them point at the image base instead. */
    int index = argc > 2 ? 1 : 0;
    const char *first = names[index];
    const char *second = names[index + 1];
    if (strcmp(first, "alpha") != 0 || strcmp(second, "beta") != 0) {
        /* Unbuffered evidence for the host gate: a loader that drops the RELA
         * addend leaves these pointing at the image base. */
        dprintf(2, "pie: BAD names[%d]=%p names[%d]=%p base=%p\n", index, (const void *)first, index + 1, (const void *)second,
                (const void *)(uintptr_t)&names);
        return 99;
    }
    printf("pie: base=%p names=%s,%s counter=%d argc=%d argv0=%s\n", (void *)(uintptr_t)&names, first, second, counter, argc,
           argc > 0 ? argv[0] : "(none)");
    return 7;
}
